//! `confed init` — authenticate, bind the directory to a space, create state.
//!
//! Split in two: [`prepare`] before the async runtime starts, since it may prompt
//! and read the OS keyring, then [`run`].

use crate::cli::InitArgs;
use crate::context::Context;
use crate::output::Output;
use crate::prompt;
use confed_api::{Auth, ConfluenceClient, Flavor, Secret, User};
use confed_core::config::{self, Source};
use confed_core::error::{ConfedError, Result};
use confed_core::session::{AuthMethod, SecretBackend, Session, SessionStore};
use confed_core::state::now;
use confed_core::workspace::{self, Workspace};
use serde_json::json;
use std::fmt::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The server, credential and space to initialize with, as [`prepare`] gathers
/// them; not yet checked against the server.
#[derive(Clone)]
pub struct InitInput {
    /// The Confluence base URL, without a trailing slash.
    pub base_url: String,
    /// The Cloud account's email or the Data Center username; `None` for a
    /// personal access token.
    pub username: Option<String>,
    /// The API token, personal access token or password.
    pub secret: Secret,
    /// The flavor, when given or told by the URL; `None` has [`connect`] ask the
    /// server.
    pub flavor_hint: Option<Flavor>,
    /// The space key; `None` when the user is still to choose one.
    pub space: Option<String>,
    /// Where to keep the credential; `None` for the OS keyring, or the file where
    /// there is none.
    pub credential_store: Option<SecretBackend>,
}

/// What `clone` knows before the credential is looked up, for [`prepare_with`].
#[derive(Default)]
pub struct Known {
    /// The base URL out of a space URL given as the source.
    pub base_url: Option<String>,
    /// The space key given, or taken out of that URL.
    pub space: Option<String>,
    /// The workspace `clone --from` borrows from.
    pub from: Option<Borrowed>,
}

/// An existing workspace whose server and credential a new one reuses. Its settings
/// give way to flags and the environment, and come before asking the user.
pub struct Borrowed {
    /// The directory of that workspace.
    pub root: PathBuf,
    /// Its Confluence base URL.
    pub base_url: String,
    /// Its server's flavor.
    pub flavor: Flavor,
    /// Its stored session, which says where its secret is.
    pub session: Session,
}

impl Borrowed {
    /// The workspace `path` is in, without its secret, which is read later and only
    /// when no flag or variable supplies one.
    ///
    /// # Errors
    ///
    /// `ConfedError::Usage` when `path` is in no workspace or its workspace has no
    /// stored credential; whatever reading its settings gives.
    pub fn load(path: &Path) -> Result<Self> {
        let ws = Workspace::discover(path).map_err(|_| {
            ConfedError::usage_with_hint(
                format!("{} is not a confed workspace", path.display()),
                "point --from at a folder made by `confed init` or `confed clone`",
            )
        })?;
        let root = ws.root().to_path_buf();
        // Opening the store would create it, in somebody else's workspace (ADR-0021#d122)
        let session = if SessionStore::exists(&root) {
            ws.session()?
        } else {
            None
        }
        .ok_or_else(|| {
            ConfedError::usage_with_hint(
                format!("{} has no stored credential", root.display()),
                "run `confed init` there first, or pass --token",
            )
        })?;
        let base_url = ws.base_url()?.unwrap_or_else(|| session.base_url.clone());
        let flavor = ws.flavor()?.unwrap_or(session.flavor);
        Ok(Self {
            root,
            base_url,
            flavor,
            session,
        })
    }

    fn secret(&self, interactive: bool) -> Result<Option<Secret>> {
        let root = self.root.display();
        // A keyring read can raise a dialog nobody is there to answer (SPEC-0005#s21)
        if self.session.secret_backend == SecretBackend::Keyring && !interactive {
            return Err(ConfedError::usage_with_hint(
                format!("the credential of {root} is in the OS keyring, and reading it may prompt"),
                format!(
                    "pass --token or set CONFED_TOKEN, or run `confed -C {root} config --no-keychain` \
                     so it can be read without a prompt"
                ),
            ));
        }
        let problem = match SessionStore::open(&self.root)?.load_secret(&self.session) {
            Ok(Some(secret)) if !secret.is_empty() => return Ok(Some(secret)),
            Ok(_) => "nothing is stored".to_string(),
            Err(e) => e.full_message(),
        };
        if interactive {
            eprintln!("warning: could not read the credential of {root} ({problem})");
            return Ok(None);
        }
        Err(ConfedError::usage_with_hint(
            format!("could not read the credential of {root}: {problem}"),
            "pass --token or set CONFED_TOKEN",
        ))
    }
}

/// Gather what `init` needs, from flags, the environment, stored settings and the
/// user. Call it before entering the async runtime.
///
/// # Errors
///
/// `ConfedError::Usage` when the base URL, the username Cloud needs or the token is
/// missing and nobody can be asked, `ConfedError::Auth` for an empty token, and
/// whatever reading a stored credential gives.
pub fn prepare(ctx: &mut Context, args: &InitArgs) -> Result<InitInput> {
    prepare_with(ctx, args, Known::default())
}

/// [`prepare`], starting from what `clone` already knows.
///
/// # Errors
///
/// As [`prepare`]; also `ConfedError::Usage` when the workspace borrowed from is of
/// another server or flavor than the one asked for.
pub fn prepare_with(ctx: &mut Context, args: &InitArgs, known: Known) -> Result<InitInput> {
    let from = known.from.as_ref();

    let explicit_base = ctx
        .resolver
        .lookup(&config::BASE_URL, ctx.global.base_url.as_deref())
        .filter(|r| matches!(r.source, Source::Flag | Source::Env))
        .map(|r| r.value);
    if let Some(from) = from {
        // The borrowed token goes only where it came from (ADR-0021#d122)
        for asked in known.base_url.iter().chain(explicit_base.iter()) {
            if !same_instance(asked, &from.base_url) {
                return Err(ConfedError::usage_with_hint(
                    format!(
                        "{} belongs to {}, not {asked}",
                        from.root.display(),
                        from.base_url
                    ),
                    "drop --base-url to clone from that instance, or leave out --from \
                     and pass --token for this one",
                ));
            }
        }
    }
    let base_url = match (from, known.base_url.or(explicit_base)) {
        (Some(from), _) => from.base_url.clone(),
        (None, Some(url)) => url,
        (None, None) => ctx.base_url()?.value,
    }
    .trim_end_matches('/')
    .to_string();

    let flag_flavor: Option<Flavor> = match &ctx.global.flavor {
        Some(flag) => Some(flag.parse().map_err(ConfedError::usage)?),
        None => None,
    };
    if let (Some(flag), Some(from)) = (flag_flavor, from) {
        if flag != from.flavor {
            return Err(ConfedError::usage_with_hint(
                format!(
                    "{} is a Confluence {} workspace, not {flag}",
                    from.root.display(),
                    from.flavor
                ),
                "drop --flavor, or leave out --from",
            ));
        }
    }
    let flavor_hint = flag_flavor
        .or(from.map(|f| f.flavor))
        .or_else(|| confed_api::guess_flavor(&base_url));

    // Cloud needs an email beside the API token, Data Center takes a bearer PAT (SPEC-0002#s44)
    let username = match ctx
        .resolver
        .lookup(&config::USERNAME, ctx.global.username.as_deref())
    {
        Some(resolved) => Some(resolved.value),
        None => match from.and_then(|f| f.session.username.clone()) {
            Some(username) => Some(username),
            None if flavor_hint == Some(Flavor::Cloud) => {
                Some(ctx.resolver.require(&config::USERNAME, None)?.value)
            }
            None => None,
        },
    };

    let secret = find_secret(ctx, from, flavor_hint)?;

    let credential_store = args
        .credential_store
        .as_deref()
        .map(|s| match s {
            "keyring" => SecretBackend::Keyring,
            _ => SecretBackend::Sqlite,
        })
        .or(from.map(|f| f.session.secret_backend));

    Ok(InitInput {
        base_url,
        username,
        secret,
        flavor_hint,
        space: known.space.or_else(|| {
            ctx.resolver
                .lookup(&config::SPACE, ctx.global.space_flag())
                .map(|r| r.value)
        }),
        credential_store,
    })
}

fn find_secret(
    ctx: &Context,
    from: Option<&Borrowed>,
    flavor_hint: Option<Flavor>,
) -> Result<Secret> {
    let secret = match ctx
        .resolver
        .lookup(&config::TOKEN, ctx.global.token.as_deref())
    {
        Some(resolved) => Some(Secret::new(resolved.value)),
        None => match from {
            Some(from) => from.secret(ctx.is_interactive())?,
            None => None,
        },
    };
    let secret = match secret {
        Some(secret) => secret,
        None if ctx.is_interactive() => {
            let kind = flavor_hint.map_or_else(|| "API".to_string(), |f| f.to_string());
            Secret::new(prompt::read_secret(&format!("{kind} token: "))?)
        }
        None => {
            return Err(ConfedError::missing_value(
                "API token",
                "--token",
                "CONFED_TOKEN",
            ));
        }
    };
    if secret.is_empty() {
        return Err(ConfedError::Auth("no token was provided".into()));
    }
    Ok(secret)
}

/// Whether two base URLs name the same Confluence: scheme, host, port and
/// path, ignoring case in the host and a trailing slash.
#[must_use]
pub fn same_instance(a: &str, b: &str) -> bool {
    confed_core::instance::same_instance(a, b)
}

/// Make the current directory a workspace for the space `input` names.
///
/// # Errors
///
/// As [`initialize`].
pub async fn run(ctx: &mut Context, args: &InitArgs, input: InitInput) -> Result<Output> {
    let dir = ctx.cwd.clone();
    initialize(ctx, args, input, &dir).await
}

/// Make `dir` a workspace, for `init` and `clone`: check the credential, bind the
/// space, store both, and write the agent docs. `ctx` works in it from then on.
///
/// # Errors
///
/// `ConfedError::State` when `dir` is bound to another space and `--force` was not
/// given, `ConfedError::Auth` when the server rejects the credential,
/// `ConfedError::NotFound` when there is no such space, and whatever writing the
/// workspace gives. Nothing is written before the server has accepted both.
pub async fn initialize(
    ctx: &mut Context,
    args: &InitArgs,
    input: InitInput,
    dir: &std::path::Path,
) -> Result<Output> {
    if !args.force {
        refuse_rebinding(dir, input.space.as_deref())?;
    }

    // A bad token must not leave state behind (ADR-0021#d131)
    let Connected {
        flavor,
        auth_method,
        client,
        user,
    } = connect(ctx, &input).await?;

    let space_key = resolve_space(ctx, &client, input.space.clone()).await?;
    let space = client.get_space(&space_key).await?;

    let ws = create_workspace(dir, &input.base_url, flavor, &space)?;

    let session = Session {
        base_url: input.base_url.clone(),
        flavor,
        auth_method,
        username: input.username.clone(),
        secret_backend: SecretBackend::Keyring,
        created_at: now(),
        last_verified_at: Some(now()),
    };
    let store = SessionStore::open(dir)?;
    let backend = store.save(&session, &input.secret, input.credential_store)?;

    let gitignore = workspace::ensure_gitignore(dir)?;
    let agent_docs = if args.no_agent_docs {
        Vec::new()
    } else {
        let rules = crate::commands::agent_docs::current_rules(&ws).unwrap_or(None);
        crate::commands::agent_docs::write(
            dir,
            &input.base_url,
            flavor,
            &space.id.key,
            rules.as_ref(),
        )?
    };

    let mut created = vec![".state.db".to_string(), ".session.db".to_string()];
    created.extend(agent_docs.iter().cloned());

    let style = &ctx.style;
    let mut human = String::new();
    let _ = writeln!(
        human,
        "Authenticated as {} on Confluence {}",
        style.bold(&user.display_name),
        flavor
    );
    let _ = writeln!(
        human,
        "Bound this directory to space {} ({})",
        style.bold(&space.id.key),
        space.name
    );
    let _ = writeln!(
        human,
        "Credentials stored in {}",
        match backend {
            SecretBackend::Keyring => "the OS keyring",
            SecretBackend::Sqlite => ".session.db (mode 0600)",
        }
    );
    if !gitignore.is_empty() {
        let _ = writeln!(human, "Added to .gitignore: {}", gitignore.join(", "));
    }
    if !agent_docs.is_empty() {
        let _ = writeln!(human, "Wrote {}", agent_docs.join(" and "));
    }
    let _ = writeln!(
        human,
        "\n{}",
        style.dim("Next: `confed pull` to download the space.")
    );

    let result = json!({
        "base_url": input.base_url,
        "flavor": flavor.as_str(),
        "user": {
            "account_id": user.account_id,
            "display_name": user.display_name,
            "email": user.email,
        },
        "space": { "key": space.id.key, "id": space.id.numeric, "name": space.name },
        "credential_store": backend.as_str(),
        "created": created,
        "gitignore_added": gitignore,
    });

    let mut output = Output::new(result, human);
    if backend == SecretBackend::Sqlite && input.credential_store.is_none() {
        output = output.warn(
            "no OS keyring was available, so the token is stored in .session.db (mode 0600); \
             prefer CONFED_TOKEN in CI",
        );
    }
    if let Some(warning) = crate::context::plain_http_warning(&input.base_url) {
        output = output.warn(warning);
    }
    ctx.set_workspace(ws);
    Ok(output)
}

fn refuse_rebinding(dir: &Path, requested: Option<&str>) -> Result<()> {
    let bound = Workspace::open(dir).and_then(|ws| ws.space_key());
    match (bound, requested) {
        (Ok(bound), Some(space)) if space != bound => Err(ConfedError::state_with_hint(
            format!("this directory is already bound to space {bound}"),
            "use --force to re-bind it, or run `confed init` in an empty directory",
        )),
        _ => Ok(()),
    }
}

fn create_workspace(
    dir: &Path,
    base_url: &str,
    flavor: Flavor,
    space: &confed_api::Space,
) -> Result<Workspace> {
    let ws = Workspace::create(dir)?;
    let state = ws.state();
    state.set_meta("base_url", base_url)?;
    state.set_meta("flavor", flavor.as_str())?;
    state.set_meta("space_key", &space.id.key)?;
    if let Some(numeric) = &space.id.numeric {
        state.set_meta("space_id", numeric)?;
    }
    state.set_meta("space_name", &space.name)?;
    Ok(ws)
}

/// What [`connect`] found: a client whose credential the server has accepted.
pub struct Connected {
    /// The server's flavor, given or detected.
    pub flavor: Flavor,
    /// How the credential is sent.
    pub auth_method: AuthMethod,
    /// The client, ready for requests.
    pub client: Arc<dyn ConfluenceClient>,
    /// Whose credential it is.
    pub user: User,
}

/// Work out the flavor and the auth method, and check the credential with the
/// server. Writes nothing.
///
/// # Errors
///
/// `ConfedError::Auth` when the server rejects the credential,
/// `ConfedError::Network` when it cannot be reached, and whatever detecting the
/// flavor gives.
pub async fn connect(ctx: &Context, input: &InitInput) -> Result<Connected> {
    let flavor = if let Some(flavor) = input.flavor_hint {
        flavor
    } else {
        let auth = build_auth(input, AuthMethod::Pat);
        confed_api::detect_flavor(&input.base_url, auth).await?
    };

    let auth_method = match (flavor, &input.username) {
        (Flavor::Cloud, _) => AuthMethod::ApiToken,
        (Flavor::DataCenter, None) => AuthMethod::Pat,
        (Flavor::DataCenter, Some(_)) => AuthMethod::Basic,
    };
    let client = ctx.client_for(flavor, &input.base_url, build_auth(input, auth_method))?;

    let user = client.whoami().await.map_err(|e| match e {
        confed_api::ApiError::Auth(msg) | confed_api::ApiError::Forbidden(msg) => {
            ConfedError::Auth(format!(
                "could not authenticate against {}: {msg}",
                input.base_url
            ))
        }
        other => other.into(),
    })?;
    Ok(Connected {
        flavor,
        auth_method,
        client,
        user,
    })
}

fn build_auth(input: &InitInput, method: AuthMethod) -> Auth {
    match method {
        AuthMethod::Pat => Auth::Bearer(input.secret.clone()),
        AuthMethod::ApiToken | AuthMethod::Basic => Auth::Basic {
            user: input.username.clone().unwrap_or_default(),
            secret: input.secret.clone(),
        },
    }
}

async fn resolve_space(
    ctx: &Context,
    client: &Arc<dyn ConfluenceClient>,
    requested: Option<String>,
) -> Result<String> {
    if let Some(key) = requested {
        return Ok(key);
    }
    if !ctx.is_interactive() {
        return Err(ConfedError::missing_value(
            "space key",
            "--space",
            "CONFED_SPACE",
        ));
    }

    let spaces = client.list_spaces(Some(200)).await?;
    if spaces.is_empty() {
        return Err(ConfedError::NotFound(
            "no spaces are visible to this account".into(),
        ));
    }
    let labels: Vec<String> = spaces
        .iter()
        .map(|s| format!("{:<12} {}", s.id.key, s.name))
        .collect();
    let choice = prompt::select("Which space should this directory track?", &labels)?;
    spaces
        .into_iter()
        .nth(choice)
        .map(|s| s.id.key)
        .ok_or_else(|| ConfedError::usage("no space was chosen"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_same_instance_is_recognised_however_it_is_spelled() {
        assert!(same_instance(
            "https://wiki.example.test",
            "https://wiki.example.test/"
        ));
        assert!(same_instance(
            "https://Wiki.Example.Test/confluence",
            "https://wiki.example.test/confluence/"
        ));
        assert!(same_instance(
            "https://wiki.example.test:443",
            "https://wiki.example.test"
        ));

        assert!(!same_instance(
            "https://wiki.example.test",
            "http://wiki.example.test"
        ));
        assert!(!same_instance(
            "https://wiki.example.test",
            "https://wiki.corp"
        ));
        assert!(!same_instance(
            "https://wiki.example.test",
            "https://wiki.example.test/confluence"
        ));
        assert!(!same_instance(
            "http://127.0.0.1:8090",
            "http://127.0.0.1:8091"
        ));
    }

    #[test]
    fn a_keyring_credential_is_not_read_without_a_terminal() {
        let dir = tempfile::tempdir().unwrap();
        let borrowed = Borrowed {
            root: dir.path().to_path_buf(),
            base_url: "https://wiki.example.test".into(),
            flavor: Flavor::DataCenter,
            session: Session {
                base_url: "https://wiki.example.test".into(),
                flavor: Flavor::DataCenter,
                auth_method: AuthMethod::Pat,
                username: None,
                secret_backend: SecretBackend::Keyring,
                created_at: now(),
                last_verified_at: None,
            },
        };
        let err = borrowed.secret(false).unwrap_err();
        assert_eq!(err.exit_code(), confed_core::ExitCode::Usage);
        let hint = err.hint().unwrap();
        assert!(hint.contains("--token"), "{hint}");
        assert!(hint.contains("config --no-keychain"), "{hint}");
        assert!(
            !dir.path().join(".session.db").exists(),
            "nothing was opened"
        );
    }

    #[test]
    fn a_source_that_is_not_a_workspace_is_a_usage_error() {
        let dir = tempfile::tempdir().unwrap();
        let err = Borrowed::load(dir.path()).err().unwrap();
        assert_eq!(err.exit_code(), confed_core::ExitCode::Usage);

        Workspace::create(dir.path()).unwrap();
        let err = Borrowed::load(dir.path()).err().unwrap();
        assert!(err.to_string().contains("no stored credential"), "{err}");
        assert!(!SessionStore::exists(dir.path()));
    }
}
