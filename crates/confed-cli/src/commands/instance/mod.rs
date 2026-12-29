//! `confed instance`: one workspace per space of one Confluence, managed together from an
//! instance root (ADR-0018).
//!
//! Each command runs in two halves: [`prepare`] before the async runtime starts, [`run`]
//! inside it.

mod create;
mod fanout;
mod locate;
mod mv;
mod setup;

use crate::cli::InstanceCommand;
use crate::context::Context;
use crate::output::{ErrorEntry, Output};
use confed_api::{Auth, ConfluenceClient, Flavor, Secret};
use confed_core::config;
use confed_core::error::{ConfedError, ExitCode, Result};
use confed_core::instance::{Instance, Member};
use confed_core::session::{AuthMethod, Session, SessionStore};
use futures::StreamExt;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fmt::Write;
use std::path::Path;
use std::sync::Arc;

/// What [`prepare`] gathered for [`run`].
pub enum Prepared {
    /// Nothing: the command needs no server.
    Offline,
    /// A credential for the whole instance.
    Connection(Connection),
    /// For `instance init`: what `confed init` would gather.
    Init(crate::commands::init::InitInput),
    /// For `instance adopt`: the credential to share, or `None` when none is to be shared.
    Adopt(Option<Connection>),
}

/// The instance's base URL, flavor and credential, read once for the whole command.
#[derive(Clone)]
pub struct Connection {
    /// The base URL the instance root records.
    pub base_url: String,
    /// Cloud or Data Center: `--flavor`, else what the root records.
    pub flavor: Flavor,
    /// How the secret is sent.
    pub auth_method: AuthMethod,
    /// The account's username or e-mail; a personal access token is sent without it.
    pub username: Option<String>,
    /// The token or password.
    pub secret: Secret,
    /// Where the credential came from, for messages: a flag, a variable or a session file.
    pub source: String,
    /// The stored session found first, even when a flag gave the secret; `None` when no
    /// session is stored.
    pub session: Option<Session>,
    /// Members that keep a credential of their own, by space key. An `Err` says why one
    /// could not be read. Empty when the credential was given by flag or environment.
    pub members: BTreeMap<String, std::result::Result<Connection, String>>,
}

/// The clients a command that visits every space uses, all under one request ceiling.
pub struct Clients {
    /// The client of every member with no credential of its own.
    pub shared: Arc<dyn ConfluenceClient>,
    own: BTreeMap<String, std::result::Result<Arc<dyn ConfluenceClient>, String>>,
}

impl Clients {
    fn for_member(&self, key: &str) -> Result<Arc<dyn ConfluenceClient>> {
        match self.own.get(key) {
            Some(Ok(client)) => Ok(client.clone()),
            Some(Err(problem)) => Err(ConfedError::Auth(format!(
                "the credential in this workspace's .session.db could not be read: {problem}"
            ))),
            None => Ok(self.shared.clone()),
        }
    }
}

impl Connection {
    /// The credential in the form a client takes.
    #[must_use]
    pub fn auth(&self) -> Auth {
        match self.auth_method {
            AuthMethod::Pat => Auth::Bearer(self.secret.clone()),
            AuthMethod::ApiToken | AuthMethod::Basic => Auth::Basic {
                user: self.username.clone().unwrap_or_default(),
                secret: self.secret.clone(),
            },
        }
    }

    /// A client for the instance's own credential.
    ///
    /// # Errors
    ///
    /// Fails when the HTTP client cannot be built from the base URL and credential.
    pub fn client(&self, ctx: &Context) -> Result<Arc<dyn ConfluenceClient>> {
        ctx.client_for(self.flavor, &self.base_url, self.auth())
    }

    /// The clients for a command that visits every space.
    ///
    /// # Errors
    ///
    /// Fails when one of them cannot be built from its base URL and credential.
    pub fn clients(&self, ctx: &Context) -> Result<Clients> {
        let shared = self.client(ctx)?;
        let limit = Arc::new(tokio::sync::Semaphore::new(
            match ctx.concurrency() {
                0 => shared.capabilities().max_request_concurrency,
                n => n,
            }
            .max(1),
        ));
        let shared =
            ctx.client_with_limit(self.flavor, &self.base_url, self.auth(), limit.clone())?;
        let mut own = BTreeMap::new();
        for (key, member) in &self.members {
            let client = match member {
                Ok(c) => {
                    Ok(ctx.client_with_limit(c.flavor, &c.base_url, c.auth(), limit.clone())?)
                }
                Err(problem) => Err(problem.clone()),
            };
            own.insert(key.clone(), client);
        }
        Ok(Clients { shared, own })
    }
}

/// Gathers what `command` needs before the async runtime starts: it may prompt, and it
/// reads the OS keyring, which blocks.
///
/// # Errors
///
/// Fails when a command that needs the server has no credential or base URL, when a
/// stored one cannot be read, and when this is no instance root.
pub fn prepare(ctx: &mut Context, command: &InstanceCommand) -> Result<Prepared> {
    use InstanceCommand as I;
    Ok(match command {
        I::Init(args) => Prepared::Init(setup::prepare_init(ctx, args)?),
        I::Adopt(args) => Prepared::Adopt(setup::prepare_adopt(ctx, args)?),
        I::Spaces(args) if !args.remote => Prepared::Offline,
        I::Status(args) if !args.fetch => Prepared::Offline,
        I::Locate(args) if !args.remote => Prepared::Offline,
        I::Tree(args) if !args.remote => Prepared::Offline,
        I::Add(_) | I::Remove(_) | I::Journal(_) => Prepared::Offline,
        I::Doctor(args) if args.offline => Prepared::Offline,
        _ => Prepared::Connection(read_connection(ctx, &ctx.instance()?)?),
    })
}

/// Runs one `confed instance` command. `prepared` is what [`prepare`] returned for it.
///
/// # Errors
///
/// Fails when the command itself does. A failure in one space of several is in the
/// output instead, with its exit code.
pub async fn run(
    ctx: &mut Context,
    command: InstanceCommand,
    prepared: Prepared,
) -> Result<Output> {
    use InstanceCommand as I;
    let action = command.name();
    let connection = match prepared {
        Prepared::Init(input) => {
            let I::Init(args) = &command else {
                unreachable!("prepare returns Init for init alone")
            };
            return Ok(tag(setup::init(ctx, args, input).await?, action));
        }
        Prepared::Adopt(connection) => {
            let I::Adopt(args) = &command else {
                unreachable!("prepare returns Adopt for adopt alone")
            };
            return Ok(tag(setup::adopt(ctx, args, connection).await?, action));
        }
        Prepared::Connection(connection) => Some(connection),
        Prepared::Offline => None,
    };
    let output = match &command {
        I::Init(_) | I::Adopt(_) => {
            unreachable!("prepare gives init and adopt their own input, taken above")
        }
        I::Spaces(args) => setup::spaces(ctx, args, connection).await?,
        I::Clone(args) => setup::clone(ctx, args, require_connection(connection)?).await?,
        I::Create(args) => create::run(ctx, args, require_connection(connection)?).await?,
        I::Add(args) => setup::add(ctx, args)?,
        I::Remove(args) => setup::remove(ctx, args)?,
        I::Status(args) => fanout::status(ctx, args, connection).await?,
        I::Fetch(args) => fanout::fetch(ctx, args, require_connection(connection)?).await?,
        I::Pull(args) => fanout::pull(ctx, args, require_connection(connection)?).await?,
        I::Push(args) => fanout::push(ctx, args, require_connection(connection)?).await?,
        I::Doctor(args) => fanout::doctor(ctx, args, connection).await?,
        I::Search(args) => fanout::search(ctx, args, require_connection(connection)?).await?,
        I::Mv(args) => mv::run(ctx, args, require_connection(connection)?).await?,
        I::Locate(args) => locate::run(ctx, args, connection).await?,
        I::Tree(args) => locate::tree(ctx, args, connection).await?,
        I::Resume(args) => mv::resume(ctx, args, require_connection(connection)?).await?,
        I::Abort(args) => mv::abort(ctx, args, require_connection(connection)?).await?,
        I::Journal(args) => mv::journal(ctx, args)?,
    };
    Ok(tag(output, action))
}

fn require_connection(connection: Option<Connection>) -> Result<Connection> {
    connection.ok_or_else(|| ConfedError::Other("this command needs a connection".into()))
}

fn tag(mut output: Output, action: &str) -> Output {
    if let Value::Object(map) = &mut output.result {
        map.insert("action".into(), json!(action));
    }
    output
}

/// Reads the instance's credential: a flag or `CONFED_TOKEN`, else the root's shared
/// session, else the first workspace's own, else a prompt.
///
/// # Errors
///
/// Fails when the root records no base URL, when `--flavor` is not one, when a stored
/// session cannot be read, and when there is no credential and nobody to ask.
pub fn read_connection(ctx: &Context, instance: &Instance) -> Result<Connection> {
    let base_url = instance.base_url()?.ok_or_else(|| {
        ConfedError::state("this instance root records no base URL; run `confed instance init`")
    })?;
    let flavor = match &ctx.global.flavor {
        Some(flag) => flag.parse().map_err(ConfedError::usage)?,
        None => instance.flavor()?.unwrap_or(Flavor::DataCenter),
    };

    let mut source = String::new();
    let mut found: Option<(SessionStore, Session)> = None;
    if SessionStore::instance_exists(instance.root()) {
        let store = SessionStore::open_instance(instance.root())?;
        if let Some(session) = store.load()? {
            source = confed_core::session::INSTANCE_SESSION_DB_FILENAME.to_string();
            found = Some((store, session));
        }
    }
    if found.is_none() {
        for member in instance.enabled_members()? {
            let dir = instance.member_dir(&member);
            if !SessionStore::exists(&dir) {
                continue;
            }
            let store = SessionStore::open(&dir)?;
            if let Some(session) = store.load()? {
                source = format!("{}/.session.db", member.dir);
                found = Some((store, session));
                break;
            }
        }
    }

    let flagged = ctx
        .resolver
        .lookup(&config::TOKEN, ctx.global.token.as_deref());
    let secret = match (&flagged, &found) {
        (Some(resolved), _) => {
            source = resolved.source.as_str().to_string();
            Secret::new(resolved.value.clone())
        }
        (None, Some((store, session))) => match store.load_secret(session)? {
            Some(secret) => secret,
            None => prompt_secret(ctx)?,
        },
        (None, None) => prompt_secret(ctx)?,
    };
    let session = found.map(|(_, session)| session);
    let username = ctx
        .resolver
        .lookup(&config::USERNAME, ctx.global.username.as_deref())
        .map(|r| r.value)
        .or_else(|| session.as_ref().and_then(|s| s.username.clone()));
    let auth_method = match (&session, flavor, &username) {
        (Some(session), _, _) => session.auth_method,
        (None, Flavor::Cloud, _) => AuthMethod::ApiToken,
        (None, Flavor::DataCenter, Some(_)) => AuthMethod::Basic,
        (None, Flavor::DataCenter, None) => AuthMethod::Pat,
    };

    // A workspace's own credential wins over the root's, below a flag (ADR-0018 §2)
    let members = if flagged.is_none() {
        member_connections(instance)?
    } else {
        BTreeMap::new()
    };
    Ok(Connection {
        base_url,
        flavor,
        auth_method,
        username,
        secret,
        source,
        session,
        members,
    })
}

fn member_connections(
    instance: &Instance,
) -> Result<BTreeMap<String, std::result::Result<Connection, String>>> {
    let mut members = BTreeMap::new();
    for member in instance.enabled_members()? {
        let dir = instance.member_dir(&member);
        if !SessionStore::exists(&dir) {
            continue;
        }
        match member_connection(&member, &dir) {
            Ok(Some(connection)) => {
                members.insert(member.space_key, Ok(connection));
            }
            Ok(None) => {}
            Err(e) => {
                members.insert(member.space_key, Err(e.full_message()));
            }
        }
    }
    Ok(members)
}

fn member_connection(member: &Member, dir: &Path) -> Result<Option<Connection>> {
    let store = SessionStore::open(dir)?;
    let Some(session) = store.load()? else {
        return Ok(None);
    };
    let secret = store
        .load_secret(&session)?
        .ok_or_else(|| ConfedError::Auth("nothing is stored".into()))?;
    Ok(Some(Connection {
        base_url: session.base_url.clone(),
        flavor: session.flavor,
        auth_method: session.auth_method,
        username: session.username.clone(),
        secret,
        source: format!("{}/.session.db", member.dir),
        session: Some(session),
        members: BTreeMap::new(),
    }))
}

fn prompt_secret(ctx: &Context) -> Result<Secret> {
    if ctx.is_interactive() {
        let value = crate::prompt::read_secret("API token: ")?;
        if !value.is_empty() {
            return Ok(Secret::new(value));
        }
    }
    Err(ConfedError::usage_with_hint(
        "no credential for this instance",
        "pass --token or set CONFED_TOKEN, or run `confed instance adopt --move-credentials` \
         (or `confed instance init`) to store one in the root",
    ))
}

/// The spaces a command visits: every enabled one, or those named with `--space`.
///
/// # Errors
///
/// Fails when `--space` names a space that is not registered, and when the register
/// cannot be read.
pub fn selected(ctx: &Context, instance: &Instance) -> Result<Vec<Member>> {
    let members = instance.enabled_members()?;
    if ctx.global.space.is_empty() {
        return Ok(members);
    }
    let mut out = Vec::new();
    for key in &ctx.global.space {
        match instance.member(key)? {
            Some(member) => {
                if !out.iter().any(|m: &Member| m.space_key == member.space_key) {
                    out.push(member);
                }
            }
            None => {
                return Err(ConfedError::usage_with_hint(
                    format!("space {key} is not registered in this instance"),
                    format!(
                        "registered: {}; `confed instance clone {key}` adds it",
                        members
                            .iter()
                            .map(|m| m.space_key.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    ),
                ))
            }
        }
    }
    Ok(out)
}

/// What one space's run of a command came to, from [`run_each_space`].
pub struct SpaceRun {
    /// The space it ran in.
    pub member: Member,
    /// The single-space command's output, or why it failed there.
    pub outcome: Result<Output>,
}

/// Runs a single-space command in each member, several at a time, each in a context of its
/// own. A failure in one does not stop the others. Results come back in key order.
pub async fn run_each_space<F, Fut>(
    ctx: &Context,
    instance: &Instance,
    members: &[Member],
    clients: Option<&Clients>,
    run: F,
) -> Vec<SpaceRun>
where
    F: Fn(Context) -> Fut,
    Fut: std::future::Future<Output = Result<Output>>,
{
    let parallel = parallelism(ctx, clients.map(|c| c.shared.as_ref()), members.len());
    let run = &run;
    let mut runs: Vec<SpaceRun> = futures::stream::iter(members.iter().cloned())
        .map(|member| async move {
            let outcome = async {
                let client = clients
                    .map(|c| c.for_member(&member.space_key))
                    .transpose()?;
                let ws = instance.open_workspace(&member)?;
                let child = Context::for_member(ctx, ws, client)?;
                run(child).await
            }
            .await;
            SpaceRun { member, outcome }
        })
        .buffer_unordered(parallel)
        .collect()
        .await;
    runs.sort_by(|a, b| a.member.space_key.cmp(&b.member.space_key));
    runs
}

fn parallelism(ctx: &Context, client: Option<&dyn ConfluenceClient>, spaces: usize) -> usize {
    let cap = match ctx.concurrency() {
        0 => client.map_or(4, |c| c.capabilities().max_request_concurrency),
        n => n,
    };
    cap.clamp(1, spaces.max(1))
}

/// The exit code of a run over several spaces: the shared one when all agree,
/// [`ExitCode::Differences`] when some differ and the rest are fine, and
/// [`ExitCode::Partial`] otherwise.
#[must_use]
pub fn overall_exit(codes: &[ExitCode]) -> ExitCode {
    let Some(first) = codes.first() else {
        return ExitCode::Ok;
    };
    if codes.iter().all(|c| c == first) {
        return *first;
    }
    if codes
        .iter()
        .all(|c| matches!(c, ExitCode::Ok | ExitCode::Differences))
    {
        return ExitCode::Differences;
    }
    ExitCode::Partial
}

/// One output for a run over several spaces: `extra`'s fields and one entry per space with
/// its result as it is. Every failure is in `errors` too.
pub fn report(ctx: &Context, runs: Vec<SpaceRun>, extra: Value) -> Output {
    let style = &ctx.style;
    let mut human = String::new();
    let mut spaces = Vec::new();
    let mut errors = Vec::new();
    let mut warnings = Vec::new();
    let mut codes = Vec::new();

    for run in runs {
        let key = run.member.space_key.clone();
        match run.outcome {
            Ok(output) => {
                let ok = matches!(output.exit, ExitCode::Ok | ExitCode::Differences);
                codes.push(output.exit);
                let mut entry = json!({
                    "space_key": key,
                    "dir": run.member.dir,
                    "ok": ok,
                    "exit_code": output.exit.as_i32(),
                    "result": output.result,
                });
                let mut space_errors: Vec<ErrorEntry> = output.errors.clone();
                if !ok && space_errors.is_empty() {
                    space_errors.push(ErrorEntry {
                        code: output.exit.name(),
                        kind: None,
                        message: format!("finished with exit code {}", output.exit.as_i32()),
                        hint: None,
                    });
                }
                if !space_errors.is_empty() {
                    entry["errors"] = json!(space_errors);
                    errors.extend(space_errors.into_iter().map(|e| e.in_space(&key)));
                }
                if !output.warnings.is_empty() {
                    entry["warnings"] = json!(output.warnings);
                    warnings.extend(output.warnings.iter().map(|w| format!("{key}: {w}")));
                }
                spaces.push(entry);
                let mark = if ok {
                    style.bold(&key)
                } else {
                    style.red(&key)
                };
                let _ = writeln!(
                    human,
                    "{mark} {}",
                    style.dim(&format!("({})", run.member.dir))
                );
                for line in output.human.trim_end().lines() {
                    let _ = writeln!(human, "  {line}");
                }
                let _ = writeln!(human);
            }
            Err(e) => {
                codes.push(e.exit_code());
                let entry = ErrorEntry::from_error(&e);
                spaces.push(json!({
                    "space_key": key,
                    "dir": run.member.dir,
                    "ok": false,
                    "exit_code": e.exit_code().as_i32(),
                    "errors": [entry],
                }));
                let _ = writeln!(
                    human,
                    "{} {} {e}\n",
                    style.red(&key),
                    style.dim(&format!("({})", run.member.dir)),
                    e = e.full_message()
                );
                errors.push(entry.in_space(&key));
            }
        }
    }
    if spaces.is_empty() {
        let _ = writeln!(
            human,
            "No spaces are registered; `confed instance clone <KEY>` adds one."
        );
    }

    let mut result = extra;
    result["spaces"] = json!(spaces);
    let mut output = Output::new(result, human)
        .with_errors(errors)
        .warn_all(warnings);
    output.exit = overall_exit(&codes);
    output
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_overall_exit_code_follows_the_contract() {
        use ExitCode::*;
        assert_eq!(overall_exit(&[]), Ok);
        assert_eq!(overall_exit(&[Ok, Ok]), Ok);
        assert_eq!(overall_exit(&[Auth, Auth]), Auth, "all failed the same way");
        assert_eq!(overall_exit(&[Ok, Auth]), Partial);
        assert_eq!(overall_exit(&[Auth, Conflict]), Partial);
        assert_eq!(overall_exit(&[Ok, Differences]), Differences);
    }
}
