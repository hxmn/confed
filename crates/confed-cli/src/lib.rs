//! The commands of confed, the offline-first Confluence editor.
//!
//! [`main`] is the whole program. The `confed` binary calls it with the entry
//! points of the TUI, which lives in `confed-tui` and builds on the
//! [`context`], [`output`] and [`commands`] here.

pub mod changelog;
pub mod cli;
pub mod commands;
pub mod context;
pub mod output;
pub mod pageref;
pub mod progress;
pub mod prompt;

use clap::{CommandFactory, Parser};
use cli::{Cli, Command, GlobalArgs};
use confed_core::error::{ConfedError, ExitCode, Result};
use confed_core::workspace::Workspace;
use context::Context;
use output::Output;
use std::time::Instant;

/// The interactive views, which live in `confed-tui`: the app passes them to
/// [`main`], since this crate cannot depend on the TUI built on it.
#[derive(Clone, Copy)]
pub struct Views {
    /// `confed tui`.
    pub tui: TuiLauncher,
    /// The page picker behind `confed config --set rules_page_id`.
    pub pick_page: PagePicker,
}

/// Starts the interactive views for `confed tui`: `confed_tui::run`.
pub type TuiLauncher = fn(Context) -> Result<Output>;

/// Lets the user choose one page of the workspace's space, starting on the
/// page with the given id: `confed_tui::pick_page`. Returns the chosen page's
/// id, `None` when the user backs out.
pub type PagePicker = fn(&Workspace, Option<&str>) -> Result<Option<String>>;

/// Run confed for this process's arguments: print what the command produced,
/// or why it failed, and return the exit code.
pub fn main(views: Views) -> std::process::ExitCode {
    let mut cli = match Cli::try_parse() {
        Ok(cli) => cli,
        Err(error) => return usage_error(&error),
    };
    init_tracing(&cli.global);
    if let Some(path) = &cli.global.select {
        cli.global.json = true;
        if let Err(problem) = output::check_select(path) {
            let error = ConfedError::usage_with_hint(
                format!("--select cannot read {problem}"),
                "a path is keys joined by dots, `*` for every element, and [field=value] to \
                 keep the elements that match: 'permissions[subject.name=writers].operation'",
            );
            output::emit_error(cli.command.name(), &error, true, 0);
            return process_code(error.exit_code());
        }
    }

    let started = Instant::now();
    let command_name = cli.command.name();
    let json = cli.global.json;
    let select = cli.global.select.clone();

    let exit = match run(cli, views) {
        Ok(out) => {
            output::emit(
                command_name,
                &out,
                json,
                select.as_deref(),
                started.elapsed().as_millis(),
            );
            out.exit
        }
        Err(e) => {
            output::emit_error_selected(
                command_name,
                &e,
                json,
                select.as_deref(),
                started.elapsed().as_millis(),
            );
            e.exit_code()
        }
    };
    process_code(exit)
}

fn process_code(exit: ExitCode) -> std::process::ExitCode {
    std::process::ExitCode::from(u8::try_from(exit.as_i32()).unwrap_or(u8::MAX))
}

fn usage_error(error: &clap::Error) -> std::process::ExitCode {
    use clap::error::ErrorKind;
    let args: Vec<String> = std::env::args().skip(1).collect();
    let json_flag = args
        .iter()
        .any(|a| a == "--json" || a == "--select" || a.starts_with("--select="));
    let json_env = std::env::var("CONFED_JSON")
        .is_ok_and(|v| matches!(v.to_ascii_lowercase().as_str(), "1" | "true" | "yes" | "on"));
    let informational = matches!(
        error.kind(),
        ErrorKind::DisplayHelp | ErrorKind::DisplayVersion
    );
    // A script that asked for JSON gets the error envelope (ADR-0021#d115)
    if informational || !(json_flag || json_env) {
        error.exit();
    }
    let rendered = error.to_string();
    let message = rendered
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("could not read the command line")
        .trim_start_matches("error: ")
        .to_string();
    let known = Cli::command();
    let meant = args
        .iter()
        .find(|a| known.find_subcommand(a.as_str()).is_some())
        .cloned()
        .unwrap_or_else(|| "confed".to_string());
    let error = ConfedError::usage_with_hint(
        message,
        "run `confed --help` for the commands and their flags",
    );
    output::emit_error(&meant, &error, true, 0);
    process_code(error.exit_code())
}

fn run(cli: Cli, views: Views) -> Result<Output> {
    let Cli { global, command } = cli;

    if let Some(output) = describe_binary(&command) {
        return output;
    }

    let ctx = Context::build(global)?;
    let guide = stale_guide_warning(&ctx, &command);
    let moving = unfinished_move_warning(&ctx, &command);
    let output = run_in(ctx, command, views)?;
    Ok(output.warn_all(guide).warn_all(moving))
}

fn describe_binary(command: &Command) -> Option<Result<Output>> {
    match command {
        Command::Completion(args) => Some(commands::completion::run(args)),
        Command::Commands(args) => Some(commands::command_tree::run(args)),
        Command::Version(args) => Some(commands::version::run(args)),
        _ => None,
    }
}

fn unfinished_move_warning(ctx: &Context, command: &Command) -> Option<String> {
    use cli::InstanceCommand as I;
    // Run in the middle of a move, these could strand it (ADR-0021#d116)
    match command {
        Command::Instance(I::Status(_) | I::Pull(_) | I::Push(_)) => instance_move_warning(ctx),
        Command::Status(_) | Command::Pull(_) | Command::Push(_) => space_move_warning(ctx),
        _ => None,
    }
}

fn instance_move_warning(ctx: &Context) -> Option<String> {
    let entry = ctx
        .instance()
        .ok()?
        .journal_unfinished()
        .ok()?
        .into_iter()
        .next()?;
    Some(format!(
        "an unfinished move between spaces ({}, at `{}`): finish it with `confed instance \
         resume {}`, or undo it with `confed instance abort {}` if the server has not moved \
         anything yet",
        entry.id,
        entry.state.as_str(),
        entry.id,
        entry.id
    ))
}

fn space_move_warning(ctx: &Context) -> Option<String> {
    let own = ctx.workspace().ok()?.space_key().ok()?;
    let instance = ctx.instance().ok()?;
    let entry = instance
        .journal_unfinished()
        .ok()?
        .into_iter()
        .find(|entry| {
            let key = |side: &str| entry.plan[side]["key"].as_str().map(str::to_string);
            [key("source"), key("dest")].contains(&Some(own.clone()))
        })?;
    Some(format!(
        "space {own} is part of an unfinished move between spaces ({}, at `{}`): finish it \
         with `confed instance resume {}` from the instance root, or undo it with `confed \
         instance abort {}` if the server has not moved anything yet",
        entry.id,
        entry.state.as_str(),
        entry.id,
        entry.id
    ))
}

fn stale_guide_warning(ctx: &Context, command: &Command) -> Option<String> {
    // An agent would follow the rules of another confed (ADR-0021#d117)
    if let Command::Instance(command) = command {
        return stale_instance_guides(ctx, command);
    }
    if matches!(
        command,
        Command::Doctor(_) | Command::Init(_) | Command::Clone(_)
    ) {
        return None;
    }
    let root = ctx.workspace().ok()?.root().to_path_buf();
    let (_, stale) = commands::agent_docs::audit(&root);
    let (name, written_by) = stale.first()?;
    Some(format!(
        "{name} was written by {} and describes that version, not {}; \
         run `confed doctor --fix` to regenerate it",
        commands::agent_docs::writer(written_by),
        commands::agent_docs::VERSION
    ))
}

fn stale_instance_guides(ctx: &Context, command: &cli::InstanceCommand) -> Option<String> {
    use cli::InstanceCommand as I;
    if matches!(
        command,
        I::Init(_) | I::Adopt(_) | I::Doctor(_) | I::Add(_) | I::Remove(_)
    ) {
        return None;
    }
    let instance = ctx.instance().ok()?;
    let mut stale: Vec<String> = Vec::new();
    let (_, root) = commands::agent_docs::audit(instance.root());
    if let Some((name, by)) = root.first() {
        stale.push(format!("{name} ({})", commands::agent_docs::writer(by)));
    }
    for member in instance.enabled_members().ok()? {
        let (_, old) = commands::agent_docs::audit(&instance.member_dir(&member));
        if let Some((name, by)) = old.first() {
            stale.push(format!(
                "{}/{name} ({})",
                member.dir,
                commands::agent_docs::writer(by)
            ));
        }
    }
    if stale.is_empty() {
        return None;
    }
    Some(format!(
        "agent docs describe another confed than this one ({}): {}; run `confed instance \
         doctor --fix` to regenerate them",
        commands::agent_docs::VERSION,
        stale.join(", ")
    ))
}

fn run_in(mut ctx: Context, command: Command, views: Views) -> Result<Output> {
    if let Some(output) = run_offline(&mut ctx, &command, views) {
        return output;
    }

    // The TUI drives its own runtime from a synchronous event loop (ADR-0021#d118)
    if matches!(command, Command::Tui) {
        return (views.tui)(ctx);
    }

    let prepared = prepare(&mut ctx, &command)?;

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| ConfedError::io("starting the async runtime", e))?;

    let graceful = stops_between_pages(&command);
    let output = runtime.block_on(async {
        watch_interrupts(graceful);
        dispatch(ctx, command, prepared).await
    })?;
    if graceful && confed_core::interrupt::requested() {
        let mut output = output.warn(
            "interrupted: stopped after the page in hand; what is listed was done, and running \
             the command again finishes the rest",
        );
        output.exit = ExitCode::Interrupted;
        return Ok(output);
    }
    Ok(output)
}

fn run_offline(ctx: &mut Context, command: &Command, views: Views) -> Option<Result<Output>> {
    let output = match command {
        Command::Config(args) => commands::config::run(ctx, args, views.pick_page),
        Command::Status(args) if !args.fetch => commands::status::run(ctx, args),
        Command::Diff(args) if !args.remote && args.version.is_none() => {
            commands::diff::run(ctx, args)
        }
        Command::Resolve(args) => commands::resolve::run(ctx, args),
        Command::New(args) if !args.push => commands::new::run(ctx, args),
        Command::Log(args) if args.local => commands::log::run_local(ctx, args),
        Command::Mkdocs(args) => commands::mkdocs::run(ctx, args),
        Command::Tree(args) if !args.remote => commands::tree::run(ctx, args),
        Command::Mv(args) if !args.push => commands::mv::run(ctx, args),
        Command::Rm(args) if !args.push || args.dry_run => commands::rm::run(ctx, args),
        _ => return None,
    };
    Some(output)
}

enum Prepared {
    Nothing,
    Init(commands::init::InitInput),
    Instance(commands::instance::Prepared),
}

fn prepare(ctx: &mut Context, command: &Command) -> Result<Prepared> {
    // The OS keyring blocks, so it is read outside the runtime (ADR-0021#d118)
    Ok(match command {
        Command::Init(args) => Prepared::Init(commands::init::prepare(ctx, args)?),
        Command::Clone(args) => Prepared::Init(commands::clone::prepare(ctx, args)?),
        Command::Instance(cmd) => Prepared::Instance(commands::instance::prepare(ctx, cmd)?),
        Command::Admin(_) => {
            commands::admin::prepare(ctx)?;
            Prepared::Nothing
        }
        _ => {
            if needs_credentials(command) {
                ctx.preload_credentials()?;
            }
            Prepared::Nothing
        }
    })
}

fn needs_credentials(command: &Command) -> bool {
    use cli::CommentCommand as C;
    match command {
        Command::Attach(args) => args.push || (args.list && args.remote),
        Command::Comment(C::Add { push, .. } | C::Reply { push, .. } | C::Resolve { push, .. }) => {
            *push
        }
        Command::Comment(C::List { refresh, .. }) => *refresh,
        Command::Open(_) => false,
        _ => true,
    }
}

fn stops_between_pages(command: &Command) -> bool {
    use cli::InstanceCommand as I;
    match command {
        Command::Fetch(_)
        | Command::Pull(_)
        | Command::Push(_)
        | Command::Clone(_)
        | Command::Comment(_)
        | Command::Instance(I::Fetch(_) | I::Pull(_) | I::Push(_) | I::Clone(_)) => true,
        Command::Status(args) => args.fetch,
        Command::Diff(args) => args.remote,
        Command::New(args) => args.push,
        Command::Mv(args) => args.push,
        Command::Rm(args) => args.push,
        _ => false,
    }
}

fn watch_interrupts(graceful: bool) {
    // A page file must not get out of step with `.state.db` (ADR-0021#d119)
    tokio::spawn(async move {
        while tokio::signal::ctrl_c().await.is_ok() {
            if !graceful || confed_core::interrupt::requested() {
                eprintln!("confed: interrupted");
                std::process::exit(ExitCode::Interrupted.as_i32());
            }
            confed_core::interrupt::request();
            eprintln!(
                "confed: stopping after the page in hand (press Ctrl-C again to quit at once)"
            );
        }
    });
}

async fn dispatch(mut ctx: Context, command: Command, prepared: Prepared) -> Result<Output> {
    let command = match (command, prepared) {
        (Command::Instance(cmd), Prepared::Instance(input)) => {
            return commands::instance::run(&mut ctx, cmd, input).await
        }
        (Command::Init(args), Prepared::Init(input)) => {
            return commands::init::run(&mut ctx, &args, input).await
        }
        (Command::Clone(args), Prepared::Init(input)) => {
            return commands::clone::run(&mut ctx, &args, input).await
        }
        (command, _) => command,
    };
    match command {
        Command::Fetch(args) => commands::fetch::run(&mut ctx, &args).await,
        Command::Pull(args) => commands::pull::run(&mut ctx, &args).await,
        Command::Push(args) => commands::push::run(&mut ctx, &args).await,
        Command::Status(args) => commands::status::run_with_fetch(&mut ctx, &args).await,
        Command::Diff(args) => commands::diff::run_remote(&mut ctx, &args).await,
        Command::New(args) => commands::new::run_and_push(&mut ctx, &args).await,
        Command::Mv(args) => commands::mv::run_and_push(&mut ctx, &args).await,
        Command::Rm(args) => commands::rm::run_and_push(&mut ctx, &args).await,
        Command::Attach(args) => commands::attach::run(&mut ctx, &args).await,
        Command::Comment(args) => commands::comment::run(&mut ctx, &args).await,
        Command::Log(args) => commands::log::run(&mut ctx, &args).await,
        Command::Restore(args) => commands::restore::run(&mut ctx, &args).await,
        Command::Open(args) => commands::open::run(&mut ctx, &args).await,
        Command::Search(args) => commands::search::run(&mut ctx, &args).await,
        Command::Spaces(args) => commands::spaces::run(&mut ctx, &args).await,
        Command::Space(args) => commands::space::run(&mut ctx, &args).await,
        Command::User(args) => commands::user::run(&mut ctx, &args).await,
        Command::Admin(args) => commands::admin::run(&mut ctx, &args).await,
        Command::Whoami(args) => commands::whoami::run(&mut ctx, &args).await,
        Command::Doctor(args) => commands::doctor::run(&mut ctx, &args).await,
        Command::Export(args) => commands::export::run(&mut ctx, &args).await,
        Command::Tree(args) => commands::tree::run_remote(&mut ctx, &args).await,
        Command::Init(_)
        | Command::Clone(_)
        | Command::Instance(_)
        | Command::Config(_)
        | Command::Resolve(_)
        | Command::Version(_)
        | Command::Completion(_)
        | Command::Commands(_)
        | Command::Mkdocs(_)
        | Command::Tui => {
            unreachable!("run_in handles these before dispatch, or passes what prepare gave")
        }
    }
}

fn init_tracing(global: &GlobalArgs) {
    use tracing_subscriber::{fmt, EnvFilter};

    let filter = match (&global.log, global.quiet, global.verbose) {
        (Some(explicit), _, _) => EnvFilter::new(explicit.clone()),
        (None, true, _) => EnvFilter::new("error"),
        (None, false, 0) => EnvFilter::new("warn"),
        (None, false, 1) => EnvFilter::new("confed=info"),
        (None, false, 2) => EnvFilter::new("confed=debug"),
        (None, false, _) => EnvFilter::new("trace"),
    };

    let _ = fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .with_target(global.verbose > 1)
        .without_time()
        .try_init();
}

#[cfg(test)]
mod tests {
    use confed_core::error::ExitCode;

    #[test]
    fn exit_codes_leave_the_process_with_the_documented_number() {
        for code in [
            ExitCode::Ok,
            ExitCode::Usage,
            ExitCode::Conflict,
            ExitCode::State,
            ExitCode::Differences,
            ExitCode::Interrupted,
        ] {
            assert_eq!(
                u8::try_from(code.as_i32()).map(i32::from),
                Ok(code.as_i32())
            );
        }
    }
}
