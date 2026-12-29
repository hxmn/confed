//! Everything a command needs: resolved configuration, the workspace, and a
//! client.

use crate::cli::GlobalArgs;
use crate::output::Style;
use crate::prompt::TtyPrompter;
use confed_api::SpaceId;
use confed_api::{Auth, ConfluenceClient, Flavor, Secret};
use confed_cloud::CloudClient;
use confed_core::config::{self, ConfigResolver, NoPrompt, Resolved};
use confed_core::error::{ConfedError, Result};
use confed_core::instance::Instance;
use confed_core::session::{AuthMethod, Session, SessionStore};
use confed_core::sync::SyncEngine;
use confed_core::workspace::Workspace;
use confed_dc::DcClient;
use std::path::PathBuf;
use std::sync::Arc;

/// What one run of a command works with: its global options, the workspace and
/// instance root it was started in, and the way to its server.
pub struct Context {
    /// The options every command takes.
    pub global: GlobalArgs,
    /// The directory confed runs in: `-C`, else the process's own.
    pub cwd: PathBuf,
    /// Settings, looked up in the order flag, environment, stored, prompt.
    pub resolver: ConfigResolver,
    /// How to paint the text people read.
    pub style: Style,
    workspace: Option<Workspace>,
    workspace_error: Option<(confed_core::ExitCode, String, Option<String>)>,
    instance_root: Option<PathBuf>,
    secret: Option<Secret>,
    client: Option<Arc<dyn ConfluenceClient>>,
}

impl Context {
    /// Find the workspace and instance root of the current directory, if any, and
    /// set up configuration. No workspace is not an error here: [`Self::workspace`]
    /// reports it to the command that needs one.
    ///
    /// # Errors
    ///
    /// `ConfedError::Io` when the current directory cannot be read; whatever
    /// reading the workspace's stored settings gives.
    pub fn build(global: GlobalArgs) -> Result<Self> {
        let cwd = match &global.directory {
            Some(dir) => dir.clone(),
            None => std::env::current_dir()
                .map_err(|e| ConfedError::io("resolving the current directory", e))?,
        };

        let (workspace, workspace_error) = match Workspace::discover(&cwd) {
            Ok(ws) => (Some(ws), None),
            Err(e) if e.is_not_initialized() => (None, None),
            Err(e) => (
                None,
                Some((
                    e.exit_code(),
                    e.full_message(),
                    e.hint().map(str::to_string),
                )),
            ),
        };
        let instance_root = match &workspace {
            Some(ws) => ws
                .root()
                .parent()
                .and_then(confed_core::instance::find_root),
            None => confed_core::instance::find_root(&cwd),
        };
        let interactive = global.interactive();
        let mut resolver = if interactive {
            ConfigResolver::from_env(true, Box::new(TtyPrompter))
        } else {
            ConfigResolver::from_env(false, Box::new(NoPrompt))
        };

        if let Some(ws) = &workspace {
            resolver = resolver.with_stored(ws.stored_config()?);
        }

        let style = Style::detect(global.json);
        Ok(Self {
            global,
            cwd,
            resolver,
            style,
            workspace,
            workspace_error,
            instance_root,
            secret: None,
            client: None,
        })
    }

    /// A context for one member workspace of an instance command: it never
    /// prompts, prints nothing of its own, and uses the instance's client.
    ///
    /// # Errors
    ///
    /// Whatever reading the workspace's stored settings gives.
    pub fn for_member(
        parent: &Context,
        ws: Workspace,
        client: Option<Arc<dyn ConfluenceClient>>,
    ) -> Result<Self> {
        let mut global = parent.global.clone();
        global.directory = Some(ws.root().to_path_buf());
        global.non_interactive = true;
        global.silent = true;
        let resolver =
            ConfigResolver::from_env(false, Box::new(NoPrompt)).with_stored(ws.stored_config()?);
        Ok(Self {
            cwd: ws.root().to_path_buf(),
            style: Style::plain(),
            resolver,
            instance_root: parent.instance_root.clone(),
            workspace: Some(ws),
            workspace_error: None,
            secret: parent.secret.clone(),
            client,
            global,
        })
    }

    /// The instance root this directory is in, opened.
    ///
    /// # Errors
    ///
    /// `ConfedError::State` when there is none; whatever opening its database gives.
    pub fn instance(&self) -> Result<Instance> {
        let root = self.instance_root.as_ref().ok_or_else(not_an_instance)?;
        Instance::open(root)
    }

    /// The directory of the instance root this directory is in, if any.
    #[must_use]
    pub fn instance_root(&self) -> Option<&std::path::Path> {
        self.instance_root.as_deref()
    }

    fn is_member(&self, key: &str) -> bool {
        self.instance()
            .ok()
            .and_then(|i| i.member(key).ok().flatten())
            .is_some()
    }

    /// Use this client instead of building one, as an instance command does to
    /// share one between its spaces.
    pub fn set_client(&mut self, client: Arc<dyn ConfluenceClient>) {
        self.client = Some(client);
    }

    /// The workspace this directory is in.
    ///
    /// # Errors
    ///
    /// `ConfedError::State` when there is none, with other advice at an instance
    /// root, and the reason when the one here could not be opened.
    pub fn workspace(&self) -> Result<&Workspace> {
        self.workspace.as_ref().ok_or_else(|| self.no_workspace())
    }

    fn no_workspace(&self) -> ConfedError {
        if let Some((exit, message, hint)) = &self.workspace_error {
            let message = format!("the workspace here could not be opened: {message}");
            return match exit {
                confed_core::ExitCode::State => ConfedError::State {
                    message,
                    hint: hint.clone(),
                },
                _ => ConfedError::Other(match hint {
                    Some(hint) => format!("{message} ({hint})"),
                    None => message,
                }),
            };
        }
        match &self.instance_root {
            Some(root) => ConfedError::state_with_hint(
                format!(
                    "{} is an instance root, not a workspace: each space is in a directory of its own",
                    root.display()
                ),
                "run `confed instance …` here (status, pull, push, …), or `confed -C <KEY> …` \
                 for one space",
            ),
            None => ConfedError::not_initialized(),
        }
    }

    /// The workspace this directory is in, to be changed.
    ///
    /// # Errors
    ///
    /// As [`Self::workspace`].
    pub fn workspace_mut(&mut self) -> Result<&mut Workspace> {
        if self.workspace.is_none() {
            return Err(self.no_workspace());
        }
        self.workspace
            .as_mut()
            .ok_or_else(ConfedError::not_initialized)
    }

    /// Move the workspace out of the context, for the TUI, which owns it from then
    /// on.
    ///
    /// # Errors
    ///
    /// As [`Self::workspace`].
    pub fn take_workspace(&mut self) -> Result<Workspace> {
        self.workspace.take().ok_or_else(|| self.no_workspace())
    }

    /// Whether this directory is in a workspace that could be opened.
    #[must_use]
    pub fn has_workspace(&self) -> bool {
        self.workspace.is_some()
    }

    /// Work in `ws` from here on, as `init` and `clone` do in the one they made.
    pub fn set_workspace(&mut self, ws: Workspace) {
        self.workspace = Some(ws);
    }

    /// Whether the user can be asked something.
    #[must_use]
    pub fn is_interactive(&self) -> bool {
        self.resolver.is_interactive()
    }

    /// The Confluence base URL and where it came from, asked for when missing.
    ///
    /// # Errors
    ///
    /// `ConfedError::Usage` when it is set nowhere and nobody can be asked.
    pub fn base_url(&self) -> Result<Resolved<String>> {
        self.resolver
            .require(&config::BASE_URL, self.global.base_url.as_deref())
    }

    /// The space key and where it came from, asked for when missing.
    ///
    /// # Errors
    ///
    /// `ConfedError::Usage` when it is set nowhere and nobody can be asked.
    pub fn space_key(&self) -> Result<Resolved<String>> {
        self.resolver
            .require(&config::SPACE, self.global.space_flag())
    }

    /// How many requests may be in flight at once; 0 leaves it to the client.
    #[must_use]
    pub fn concurrency(&self) -> usize {
        self.global
            .concurrency
            .or_else(|| {
                self.resolver
                    .lookup(&config::CONCURRENCY, None)
                    .and_then(|r| r.value.parse().ok())
            })
            .unwrap_or(0)
    }

    /// The time between requests that `--rate`, `CONFED_RATE` or the `rate` setting
    /// asks for: zero for no limit, `None` to keep the flavor's default.
    #[must_use]
    pub fn request_interval(&self) -> Option<std::time::Duration> {
        let rate = self.global.rate.or_else(|| {
            self.resolver
                .lookup(&config::RATE, None)
                .and_then(|r| r.value.parse().ok())
        })?;
        Some(if rate > 0.0 {
            std::time::Duration::from_secs_f64(1.0 / rate)
        } else {
            std::time::Duration::ZERO
        })
    }

    /// The stored session: the workspace's own, else the one its instance root
    /// keeps for all its spaces.
    ///
    /// # Errors
    ///
    /// As [`Self::session_store`].
    pub fn session(&self) -> Result<Option<Session>> {
        Ok(self.session_store()?.and_then(|(_, session)| session))
    }

    /// The store the session comes from: the workspace's `.session.db`, else the
    /// instance root's. `None` when neither exists; none is created.
    ///
    /// # Errors
    ///
    /// When a store exists but cannot be opened or read.
    pub fn session_store(&self) -> Result<Option<(SessionStore, Option<Session>)>> {
        if let Some(ws) = &self.workspace {
            if SessionStore::exists(ws.root()) {
                let store = ws.session_store()?;
                let session = store.load()?;
                return Ok(Some((store, session)));
            }
        }
        if let Some(root) = &self.instance_root {
            if SessionStore::instance_exists(root) {
                let store = SessionStore::open_instance(root)?;
                let session = store.load()?;
                return Ok(Some((store, session)));
            }
        }
        Ok(None)
    }

    /// Read the credential into memory. Call it before entering the async runtime,
    /// and only for a command that talks to the server.
    ///
    /// # Errors
    ///
    /// `ConfedError::Usage` when no token is given, stored or typed in; whatever
    /// reading the session store or the OS keyring gives.
    pub fn preload_credentials(&mut self) -> Result<()> {
        let session = self.session()?;
        self.secret = Some(self.resolve_secret(session.as_ref())?);
        Ok(())
    }

    /// Use this secret instead of looking one up.
    pub fn set_secret(&mut self, secret: Secret) {
        self.secret = Some(secret);
    }

    /// The client for this workspace's server, or the one [`Self::set_client`]
    /// gave. Call [`Self::preload_credentials`] first.
    ///
    /// # Errors
    ///
    /// `ConfedError::Usage` when the base URL, username or token is missing, the
    /// flavor cannot be told, or the base URL is not the server the stored
    /// credential belongs to; whatever building the HTTP client gives.
    pub fn build_client(&self) -> Result<Arc<dyn ConfluenceClient>> {
        if let Some(client) = &self.client {
            return Ok(client.clone());
        }
        let session = self.session()?;

        let base_url = match self
            .resolver
            .lookup(&config::BASE_URL, self.global.base_url.as_deref())
        {
            Some(resolved) => resolved.value,
            None => session
                .as_ref()
                .map(|s| s.base_url.clone())
                .ok_or_else(|| {
                    ConfedError::missing_value(
                        "Confluence base URL",
                        "--base-url",
                        "CONFED_BASE_URL",
                    )
                })?,
        };

        // A stored secret goes only to the origin it was stored for (ADR-0021#d122)
        if let Some(session) = &session {
            let token_given = self
                .resolver
                .lookup(&config::TOKEN, self.global.token.as_deref())
                .is_some();
            if !token_given && !same_origin(&base_url, &session.base_url) {
                return Err(ConfedError::usage_with_hint(
                    format!(
                        "the base URL {base_url} is not the server this workspace was set up for \
                         ({})",
                        session.base_url
                    ),
                    "unset CONFED_BASE_URL or drop --base-url (and `confed config --unset base_url`); \
                     to use another server, give its token with --token or CONFED_TOKEN",
                ));
            }
        }

        let flavor = self.resolve_flavor(&base_url, session.as_ref())?;
        let auth_method = session
            .as_ref()
            .map_or_else(|| AuthMethod::default_for(flavor), |s| s.auth_method);

        let username = self
            .resolver
            .lookup(&config::USERNAME, self.global.username.as_deref())
            .map(|r| r.value)
            .or_else(|| session.as_ref().and_then(|s| s.username.clone()));

        let secret = match &self.secret {
            Some(secret) => secret.clone(),
            None => self.resolve_secret(session.as_ref())?,
        };

        let auth = match auth_method {
            AuthMethod::Pat => Auth::Bearer(secret),
            AuthMethod::ApiToken | AuthMethod::Basic => Auth::Basic {
                user: username.ok_or_else(|| {
                    ConfedError::missing_value(
                        "username or email (required for this auth method)",
                        "--user",
                        "CONFED_USERNAME",
                    )
                })?,
                secret,
            },
        };

        self.client_for(flavor, &base_url, auth)
    }

    /// A client from explicit values, for `init`, which has no session yet.
    ///
    /// # Errors
    ///
    /// When `base_url` is not a URL a client can use, or the HTTP client cannot be
    /// set up.
    pub fn client_for(
        &self,
        flavor: Flavor,
        base_url: &str,
        auth: Auth,
    ) -> Result<Arc<dyn ConfluenceClient>> {
        let concurrency = self.concurrency();
        let paced = |http: confed_api::http::Http| match self.request_interval() {
            Some(interval) => http.with_pacing(interval),
            None => http,
        };
        Ok(match flavor {
            Flavor::Cloud => {
                let client = CloudClient::new(base_url, auth, concurrency)?;
                let http = paced(client.http().clone());
                Arc::new(client.with_http(http))
            }
            Flavor::DataCenter => {
                let client = DcClient::new(base_url, auth, concurrency)?;
                let http = paced(client.http().clone());
                Arc::new(client.with_http(http))
            }
        })
    }

    /// [`Self::client_for`], drawing its requests from `limit`, which clients with
    /// other credentials share.
    ///
    /// # Errors
    ///
    /// As [`Self::client_for`].
    pub fn client_with_limit(
        &self,
        flavor: Flavor,
        base_url: &str,
        auth: Auth,
        limit: Arc<tokio::sync::Semaphore>,
    ) -> Result<Arc<dyn ConfluenceClient>> {
        let concurrency = self.concurrency();
        Ok(match flavor {
            Flavor::Cloud => {
                let client = CloudClient::new(base_url, auth, concurrency)?;
                let mut http = client.http().clone().with_limit(limit);
                if let Some(interval) = self.request_interval() {
                    http = http.with_pacing(interval);
                }
                Arc::new(client.with_http(http))
            }
            Flavor::DataCenter => {
                let client = DcClient::new(base_url, auth, concurrency)?;
                let mut http = client.http().clone().with_limit(limit);
                if let Some(interval) = self.request_interval() {
                    http = http.with_pacing(interval);
                }
                Arc::new(client.with_http(http))
            }
        })
    }

    fn resolve_flavor(&self, base_url: &str, session: Option<&Session>) -> Result<Flavor> {
        if let Some(flag) = &self.global.flavor {
            return flag.parse().map_err(ConfedError::usage);
        }
        if let Some(resolved) = self.resolver.lookup(&config::FLAVOR, None) {
            if let Ok(flavor) = resolved.value.parse() {
                return Ok(flavor);
            }
        }
        if let Some(session) = session {
            return Ok(session.flavor);
        }
        confed_api::guess_flavor(base_url).ok_or_else(|| {
            ConfedError::usage_with_hint(
                format!("could not tell whether {base_url} is Confluence Cloud or Data Center"),
                "pass --flavor cloud or --flavor dc (or run `confed init`, which probes the server)",
            )
        })
    }

    /// What the server can do, as far as its flavor says. Reads no credential, so a
    /// command that only writes files can ask.
    ///
    /// # Errors
    ///
    /// `ConfedError::Usage` when `--flavor` is none or the flavor cannot be told;
    /// whatever reading the workspace's settings gives.
    pub fn capabilities(&self) -> Result<(Flavor, confed_api::Capabilities)> {
        let flavor = match (&self.global.flavor, self.workspace.as_ref()) {
            (None, Some(ws)) => match ws.flavor()? {
                Some(flavor) => flavor,
                None => self.flavor_from_settings()?,
            },
            _ => self.flavor_from_settings()?,
        };
        let caps = match flavor {
            Flavor::Cloud => confed_api::Capabilities::cloud(),
            Flavor::DataCenter => confed_api::Capabilities::data_center(),
        };
        Ok((flavor, caps))
    }

    fn flavor_from_settings(&self) -> Result<Flavor> {
        let session = self.session()?;
        let base_url = self
            .resolver
            .lookup(&config::BASE_URL, self.global.base_url.as_deref())
            .map(|r| r.value)
            .or_else(|| session.as_ref().map(|s| s.base_url.clone()))
            .unwrap_or_default();
        self.resolve_flavor(&base_url, session.as_ref())
    }

    fn resolve_secret(&self, session: Option<&Session>) -> Result<Secret> {
        if let Some(resolved) = self
            .resolver
            .lookup(&config::TOKEN, self.global.token.as_deref())
        {
            return Ok(Secret::new(resolved.value));
        }
        if let (Some(session), Some((store, _))) = (session, self.session_store()?) {
            if let Some(secret) = store.load_secret(session)? {
                return Ok(secret);
            }
        }
        if self.is_interactive() {
            let value = crate::prompt::read_secret("API token: ")?;
            if !value.is_empty() {
                return Ok(Secret::new(value));
            }
        }
        Err(ConfedError::missing_value(
            "API token",
            "--token",
            "CONFED_TOKEN",
        ))
    }

    /// A sync engine for this workspace's space, using `client` and reporting to
    /// [`Self::progress`].
    ///
    /// # Errors
    ///
    /// As [`Self::workspace`], or when the workspace names no space.
    pub fn engine(&self, client: Arc<dyn ConfluenceClient>) -> Result<SyncEngine> {
        let ws = self.workspace()?;
        let space = SpaceId {
            key: ws.space_key()?,
            numeric: ws.space_numeric_id()?,
        };
        Ok(SyncEngine::new(client, space, self.concurrency()).with_progress(self.progress()))
    }

    /// The progress display for work in this workspace's space; see
    /// [`Self::progress_for`].
    #[must_use]
    pub fn progress(&self) -> confed_core::progress::ProgressRef {
        self.progress_for(self.workspace().ok().and_then(|ws| ws.space_key().ok()))
    }

    /// The progress display for work in `space`, as `--progress` asks. `jsonl` shows
    /// even under `--json`; `auto` is silent when nobody is watching.
    #[must_use]
    pub fn progress_for(&self, space: Option<String>) -> confed_core::progress::ProgressRef {
        match self.global.progress.as_str() {
            "none" => return confed_core::progress::none(),
            "jsonl" => return Arc::new(crate::progress::JsonlProgress::new(space)),
            _ => {}
        }
        if crate::progress::TerminalProgress::should_show(
            self.global.silent,
            self.global.quiet,
            self.global.json,
        ) {
            Arc::new(crate::progress::TerminalProgress::new())
        } else {
            confed_core::progress::none()
        }
    }

    fn cwd_prefix(&self) -> String {
        let Ok(ws) = self.workspace() else {
            return String::new();
        };
        let root = ws
            .root()
            .canonicalize()
            .unwrap_or_else(|_| ws.root().to_path_buf());
        let cwd = self.cwd.canonicalize().unwrap_or_else(|_| self.cwd.clone());
        cwd.strip_prefix(&root)
            .map(|rel| rel.to_string_lossy().replace('\\', "/"))
            .unwrap_or_default()
    }

    /// A path argument, relative to the workspace root as the workspace records
    /// paths. It is read from the current directory, then from the root. A page id
    /// comes back as it is.
    #[must_use]
    pub fn workspace_path(&self, arg: &str) -> String {
        let arg = arg.replace('\\', "/");
        let Ok(ws) = self.workspace() else { return arg };
        let is_page_id = !arg.is_empty() && arg.chars().all(|c| c.is_ascii_digit());
        if is_page_id {
            return arg;
        }
        if std::path::Path::new(&arg).is_absolute() {
            let root = ws
                .root()
                .canonicalize()
                .unwrap_or_else(|_| ws.root().to_path_buf());
            let abs = std::path::Path::new(&arg);
            let abs = abs.canonicalize().unwrap_or_else(|_| abs.to_path_buf());
            return abs
                .strip_prefix(&root)
                .map(|rel| rel.to_string_lossy().replace('\\', "/"))
                .unwrap_or(arg);
        }
        let prefix = self.cwd_prefix();
        if prefix.is_empty() {
            return normalize_rel(&arg);
        }
        let joined = normalize_rel(&format!("{prefix}/{arg}"));
        let names_something = |p: &str| {
            !p.is_empty()
                && (ws.absolute(p).exists()
                    || ws.absolute(&format!("{p}.md")).exists()
                    || ws.state().get_page_by_path(p).ok().flatten().is_some()
                    || ws
                        .state()
                        .get_page_by_path(&format!("{p}.md"))
                        .ok()
                        .flatten()
                        .is_some())
        };
        let is_glob = arg.contains('*');
        // Like git, from here first; the root is the older reading (ADR-0021#d123)
        if is_glob || names_something(&joined) || !names_something(&normalize_rel(&arg)) {
            joined
        } else {
            normalize_rel(&arg)
        }
    }

    /// [`Self::workspace_path`] of each argument.
    #[must_use]
    pub fn workspace_paths(&self, args: &[String]) -> Vec<String> {
        args.iter().map(|a| self.workspace_path(a)).collect()
    }

    /// The page id `reference` names, for a command that can work on a page the
    /// workspace does not have: as [`Self::resolve_page`], or any id as it is.
    ///
    /// # Errors
    ///
    /// As [`Self::resolve_page`], for a reference that holds no id.
    pub fn page_id_arg(&self, reference: &str) -> Result<String> {
        match self.resolve_page(reference) {
            Ok(id) => Ok(id),
            Err(_) if !reference.is_empty() && reference.chars().all(|c| c.is_ascii_digit()) => {
                Ok(reference.to_string())
            }
            Err(ConfedError::NotFound(message)) => match crate::pageref::parse(reference) {
                Some(crate::pageref::ParsedUrl {
                    target: crate::pageref::UrlRef::Page { id, .. },
                    ..
                }) => Ok(id),
                _ => Err(ConfedError::NotFound(message)),
            },
            Err(e) => Err(e),
        }
    }

    /// The id of the page `reference` names: a path, `KEY:path`, a page id or a
    /// Confluence URL.
    ///
    /// # Errors
    ///
    /// `ConfedError::NotFound` when no page of this workspace matches,
    /// `ConfedError::Usage` when the reference is to another space or a URL confed
    /// cannot read, and as [`Self::workspace`].
    pub fn resolve_page(&self, reference: &str) -> Result<String> {
        let ws = self.workspace()?;
        let own = ws.space_key().unwrap_or_default();
        if crate::pageref::is_url(reference) {
            return resolve_url(ws, &own, reference);
        }
        let is_key = |key: &str| key.eq_ignore_ascii_case(&own) || self.is_member(key);
        let reference = match split_space_ref_with(reference, is_key) {
            Some((key, path)) if key.eq_ignore_ascii_case(&own) => path,
            Some((key, _)) if self.is_member(key) => {
                return Err(ConfedError::usage_with_hint(
                    format!("`{reference}` names a page in space {key}, not in {own}"),
                    "run the command in that space's workspace, or use `confed instance` from the root",
                ));
            }
            _ => reference,
        };
        let normalized = self.workspace_path(reference);

        for candidate in [normalized.clone(), format!("{normalized}.md")] {
            if let Some(record) = ws.state().get_page_by_path(&candidate)? {
                return Ok(record.page_id);
            }
        }
        for id in [reference.trim(), normalized.as_str()] {
            if is_known(ws, id)? {
                return Ok(id.to_string());
            }
        }
        if let Some(id) = id_in_file(ws, &normalized)? {
            return Ok(id);
        }

        let prefix = self.cwd_prefix();
        let looked = if prefix.is_empty() {
            format!("`{normalized}` from the workspace root")
        } else {
            format!("`{normalized}` (from `{prefix}/`) and `{reference}` from the workspace root")
        };
        let hint = closest_page(ws, reference).map_or_else(
            || {
                "paths are relative to the current directory, then the workspace root; \
                 `confed status` lists every page"
                    .to_string()
            },
            |p| {
                format!(
                    "did you mean `{p}`? Paths are relative to the current directory, then the \
                     workspace root"
                )
            },
        );
        Err(ConfedError::NotFound(format!(
            "no page matching `{reference}`: looked for {looked}; {hint}"
        )))
    }
}

fn is_known(ws: &Workspace, id: &str) -> Result<bool> {
    Ok(ws.state().get_page(id)?.is_some() || ws.state().get_remote(id)?.is_some())
}

fn id_in_file(ws: &Workspace, local_path: &str) -> Result<Option<String>> {
    let path = ws.absolute(local_path);
    if !path.exists() {
        return Ok(None);
    }
    let content = std::fs::read_to_string(&path)
        .map_err(|e| ConfedError::io(format!("reading {local_path}"), e))?;
    Ok(confed_core::frontmatter::parse(&content, local_path)
        .ok()
        .and_then(|file| file.frontmatter.page_id().map(str::to_string)))
}

fn resolve_url(ws: &Workspace, own: &str, reference: &str) -> Result<String> {
    use crate::pageref::UrlRef;
    let parsed = crate::pageref::parse(reference).ok_or_else(|| {
        ConfedError::usage_with_hint(
            format!("`{reference}` is not a Confluence page URL"),
            "confed reads /spaces/KEY/pages/ID/…, /pages/viewpage.action?pageId=ID and \
             /display/KEY/Title",
        )
    })?;
    let elsewhere = |key: &str| {
        ConfedError::usage_with_hint(
            format!("`{reference}` is a page of space {key}, not of {own}"),
            "run the command in that space's workspace, or use `confed instance` from the root",
        )
    };
    let id = match parsed.target {
        UrlRef::Page {
            space: Some(key), ..
        } if !key.eq_ignore_ascii_case(own) => return Err(elsewhere(&key)),
        UrlRef::Page { id, .. } => id,
        UrlRef::Titled { space, .. } if !space.eq_ignore_ascii_case(own) => {
            return Err(elsewhere(&space))
        }
        UrlRef::Titled { title, .. } => {
            let tracked = ws
                .state()
                .all_pages()?
                .into_iter()
                .find(|p| p.title == title);
            let listed = || -> Result<Option<String>> {
                Ok(ws
                    .state()
                    .all_remote()?
                    .into_iter()
                    .find(|r| !r.deleted && r.title == title)
                    .map(|r| r.page_id))
            };
            match tracked.map(|p| p.page_id) {
                Some(id) => id,
                None => listed()?.ok_or_else(|| {
                    ConfedError::NotFound(format!(
                        "no page titled \"{title}\" in {own}; `confed fetch` if it is new"
                    ))
                })?,
            }
        }
        UrlRef::Space { space } => {
            return Err(ConfedError::usage(format!(
                "`{reference}` names space {space}, not a page in it"
            )))
        }
    };
    if is_known(ws, &id)? {
        return Ok(id);
    }
    Err(ConfedError::NotFound(format!(
        "page {id} is not in this workspace's space ({own}), as last fetched; `confed fetch` \
         if it is new"
    )))
}

/// Split `KEY:path`: `DOCS:Team Handbook/Onboarding.md` gives `DOCS` and
/// `Team Handbook/Onboarding.md`. `None` when what is before the colon cannot be a
/// space key, as in a Windows drive, a URL or `Plan: draft.md`.
#[must_use]
pub fn split_space_ref(reference: &str) -> Option<(&str, &str)> {
    let (key, path) = reference.split_once(':')?;
    let personal = key
        .strip_prefix('~')
        .is_some_and(|u| !u.is_empty() && !u.contains(' '));
    let plain = key.len() > 1
        && key.starts_with(|c: char| c.is_ascii_uppercase())
        && key
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit());
    if !(personal || plain) || path.starts_with("//") || path.starts_with('\\') {
        return None;
    }
    Some((key, path))
}

/// [`split_space_ref`], also taking a key that is not all capitals, such as
/// `docs`, when `is_key` knows it for a space.
pub fn split_space_ref_with(
    reference: &str,
    is_key: impl Fn(&str) -> bool,
) -> Option<(&str, &str)> {
    if let Some(found) = split_space_ref(reference) {
        return Some(found);
    }
    let (key, path) = reference.split_once(':')?;
    let shaped = key.len() > 1
        && key.starts_with(|c: char| c.is_ascii_alphabetic())
        && key.chars().all(|c| c.is_ascii_alphanumeric());
    (shaped && !path.starts_with("//") && is_key(key)).then_some((key, path))
}

fn not_an_instance() -> ConfedError {
    ConfedError::state_with_hint(
        "this directory is not inside an instance root (.confed-instance.db not found)",
        "run `confed instance init <dir> --base-url <url>`, or `confed instance adopt` in a \
         folder that holds workspaces",
    )
}

fn normalize_rel(path: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            // Climbing above the workspace is kept for the caller to refuse (ADR-0021#d123)
            ".." if parts.last().is_some_and(|p| *p != "..") => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    parts.join("/")
}

fn closest_page(ws: &confed_core::workspace::Workspace, reference: &str) -> Option<String> {
    let pages = ws.state().all_pages().ok()?;
    let wanted = reference.trim_end_matches(".md").to_lowercase();
    let name = wanted.rsplit('/').next().unwrap_or(&wanted).to_string();
    pages
        .iter()
        .map(|p| p.local_path.clone())
        .min_by_key(|path| {
            let lower = path.trim_end_matches(".md").to_lowercase();
            let file = lower.rsplit('/').next().unwrap_or(&lower).to_string();
            (file != name, edit_distance(&file, &name))
        })
        .filter(|path| {
            let lower = path.trim_end_matches(".md").to_lowercase();
            let file = lower.rsplit('/').next().unwrap_or(&lower).to_string();
            file == name || edit_distance(&file, &name) <= name.chars().count().max(3) / 3
        })
}

fn edit_distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut d = vec![vec![0usize; b.len() + 1]; a.len() + 1];
    for (i, row) in d.iter_mut().enumerate() {
        row[0] = i;
    }
    for (j, cell) in d[0].iter_mut().enumerate() {
        *cell = j;
    }
    for i in 1..=a.len() {
        for j in 1..=b.len() {
            let cost = usize::from(a[i - 1] != b[j - 1]);
            d[i][j] = (d[i - 1][j] + 1)
                .min(d[i][j - 1] + 1)
                .min(d[i - 1][j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                d[i][j] = d[i][j].min(d[i - 2][j - 2] + 1);
            }
        }
    }
    d[a.len()][b.len()]
}

pub(crate) fn plain_http_warning(base_url: &str) -> Option<String> {
    let url = url::Url::parse(base_url.trim()).ok()?;
    if url.scheme() != "http" {
        return None;
    }
    let loopback = match url.host()? {
        url::Host::Domain(name) => name.eq_ignore_ascii_case("localhost"),
        url::Host::Ipv4(ip) => ip.is_loopback(),
        url::Host::Ipv6(ip) => ip.is_loopback(),
    };
    (!loopback).then(|| {
        format!(
            "{base_url} is plain http: every request carries the token unencrypted; use the \
             https address if the server has one"
        )
    })
}

pub(crate) fn same_origin(a: &str, b: &str) -> bool {
    match (url::Url::parse(a.trim()), url::Url::parse(b.trim())) {
        (Ok(a), Ok(b)) => a.origin() == b.origin(),
        _ => a.trim().trim_end_matches('/') == b.trim().trim_end_matches('/'),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_http_is_warned_about_except_on_this_machine() {
        assert!(plain_http_warning("http://wiki.example.test").is_some());
        assert!(plain_http_warning("http://127.0.0.1:8090").is_none());
        assert!(plain_http_warning("http://localhost:8090/confluence").is_none());
        assert!(plain_http_warning("https://wiki.example.test").is_none());
    }

    #[test]
    fn origins_compare_scheme_host_and_port() {
        assert!(same_origin(
            "https://wiki.example.test/",
            "https://wiki.example.test/confluence"
        ));
        assert!(same_origin(
            "https://WIKI.example.test",
            "https://wiki.example.test:443"
        ));
        assert!(!same_origin(
            "https://wiki.example.test",
            "https://staging.example.test"
        ));
        assert!(!same_origin(
            "http://wiki.example.test",
            "https://wiki.example.test"
        ));
        assert!(!same_origin(
            "https://wiki.example.test:8443",
            "https://wiki.example.test"
        ));
    }

    #[test]
    fn relative_paths_normalize() {
        assert_eq!(normalize_rel("Handbook 1/./Test.md"), "Handbook 1/Test.md");
        assert_eq!(normalize_rel("Handbook 1/../Other.md"), "Other.md");
        assert_eq!(normalize_rel("./Test.md"), "Test.md");
    }

    #[test]
    fn space_references_are_told_from_paths() {
        assert_eq!(
            split_space_ref("DOCS:Team Handbook.md"),
            Some(("DOCS", "Team Handbook.md"))
        );
        assert_eq!(split_space_ref("ENG:"), Some(("ENG", "")));
        assert_eq!(
            split_space_ref("~alice:Notes.md"),
            Some(("~alice", "Notes.md"))
        );
        assert_eq!(split_space_ref("Team Handbook.md"), None);
        assert_eq!(
            split_space_ref("C:\\work\\a.md"),
            None,
            "a drive letter is not a key"
        );
        assert_eq!(split_space_ref("https://wiki.example.test/x"), None);
        assert_eq!(split_space_ref("Plan: draft.md"), None);
        assert_eq!(split_space_ref("Docs:a.md"), None, "keys are capitals");
        let known = |k: &str| k.eq_ignore_ascii_case("docs");
        assert_eq!(
            split_space_ref_with("docs:a.md", known),
            Some(("docs", "a.md"))
        );
        assert_eq!(split_space_ref_with("Notes:a.md", known), None);
        assert_eq!(
            split_space_ref_with("DOCS:a.md", |_| false),
            Some(("DOCS", "a.md"))
        );
    }

    #[test]
    fn edit_distance_counts_edits() {
        assert_eq!(edit_distance("test", "test"), 0);
        assert_eq!(edit_distance("tset", "test"), 1, "a swap is one edit");
        assert_eq!(edit_distance("фраза", "фразы"), 1);
    }
}
