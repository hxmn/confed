//! The commands of confed, the offline-first Confluence editor.
//!
//! [`main`] is the whole program: it parses the arguments, runs the command and
//! reports it. The `confed` binary calls it with the TUI's entry points, which
//! live in `confed-tui` and build on the [`context`], [`output`] and
//! [`commands`] here.

pub mod build;
pub mod changelog;
pub mod cli;
pub mod commands;
pub mod context;
pub mod output;
pub mod pageref;
pub mod progress;
pub mod prompt;

use anyhow::Context as _;
use clap::{CommandFactory, Parser};
use cli::{AboutArgs, Cli, Command, GlobalArgs};
use confed_core::error::{ConfedError, Result};
use confed_core::interrupt::Interrupt;
use confed_core::workspace::Workspace;
use context::Context;
use output::{Failure, Output};
use std::time::Instant;

/// The interactive views, which live in `confed-tui`. The app passes them in;
/// they are parameters so this crate does not depend on the TUI, which itself
/// builds on this crate's context and commands.
#[derive(Clone, Copy)]
pub struct Views {
    /// `confed tui`.
    pub tui: TuiLauncher,
    /// The page picker behind `confed config --set rules_page_id`.
    pub pick_page: PagePicker,
}

/// Starts the interactive views for `confed tui`: `confed_tui::run`.
pub type TuiLauncher = fn(Context) -> anyhow::Result<Output>;

/// Lets the user choose one page of the workspace's space, starting on the
/// page with the given id: `confed_tui::pick_page`. Returns the chosen page's
/// id, or `None` when the user backs out.
pub type PagePicker = fn(&Workspace, Option<&str>) -> Result<Option<String>>;

/// Run confed for this process's arguments and return its exit code.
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
            let failure = Failure::from(error);
            output::emit_error(name_of(&cli), &failure, true, 0);
            return std::process::ExitCode::from(failure.exit.as_u8());
        }
    }

    let started = Instant::now();
    let command_name = name_of(&cli);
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
            let failure = Failure::of(e);
            output::emit_error_selected(
                command_name,
                &failure,
                json,
                select.as_deref(),
                started.elapsed().as_millis(),
            );
            failure.exit
        }
    };
    std::process::ExitCode::from(exit.as_u8())
}

/// A command line clap could not read. Asked for JSON — `--json`,
/// `--select`, or `CONFED_JSON` — it is answered with the error envelope like
/// every other failure, so a script reading stdout gets JSON whatever it
/// typed; otherwise clap reports it, as it does help and the version.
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
    if error.kind() == ErrorKind::DisplayVersion && (json_flag || json_env) {
        output::emit("version", &commands::version::this_build(), true, None, 0);
        return std::process::ExitCode::SUCCESS;
    }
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
    let command = args
        .iter()
        .find(|a| known.find_subcommand(a.as_str()).is_some())
        .cloned()
        .unwrap_or_else(|| "confed".to_string());
    let failure = Failure::from(ConfedError::usage_with_hint(
        message,
        "run `confed --help` for the commands and their flags",
    ));
    output::emit_error(&command, &failure, true, 0);
    std::process::ExitCode::from(failure.exit.as_u8())
}

fn name_of(cli: &Cli) -> &'static str {
    match &cli.command {
        _ if cli.about.agents_help => "commands",
        _ if cli.about.changelog || cli.about.full_changelog => "version",
        Some(command) => command.name(),
        None => "confed",
    }
}

fn run(cli: Cli, views: Views) -> anyhow::Result<Output> {
    let Cli {
        about,
        global,
        command,
    } = cli;

    match about {
        AboutArgs {
            agents_help: true, ..
        } => return commands::command_tree::agents_help(global.flavor.as_deref()),
        AboutArgs {
            changelog: false,
            full_changelog: false,
            ..
        } => {}
        AboutArgs { full_changelog, .. } => {
            return Ok(commands::version::release_notes(full_changelog))
        }
    }
    let command = command.ok_or_else(|| {
        ConfedError::usage_with_hint(
            "no command was given",
            "run `confed --help` for the commands and their flags",
        )
    })?;

    match &command {
        Command::Completion(args) => return commands::completion::run(args),
        Command::Commands(args) => return commands::command_tree::run(args),
        Command::Version(args) => return commands::version::run(args),
        _ => {}
    }

    let ctx = Context::build(global)?;
    let guide = stale_guide_warning(&ctx, &command);
    let moving = unfinished_move_warning(&ctx, &command);
    let output = run_in(ctx, command, views)?;
    Ok(output.warn_all(guide).warn_all(moving))
}

/// A workspace that an unfinished move between spaces reads or writes is in
/// the middle of it: `status`, `pull` and `push` there say so, and how to
/// finish it, since running them meanwhile is what could strand the move.
fn unfinished_move_warning(ctx: &Context, command: &Command) -> Option<String> {
    if let Command::Instance(command) = command {
        if !matches!(
            command,
            crate::cli::InstanceCommand::Status(_)
                | crate::cli::InstanceCommand::Pull(_)
                | crate::cli::InstanceCommand::Push(_)
        ) {
            return None;
        }
        let entry = ctx
            .instance()
            .ok()?
            .journal_unfinished()
            .ok()?
            .into_iter()
            .next()?;
        return Some(format!(
            "an unfinished move between spaces ({}, at `{}`): finish it with `confed instance \
             resume {}`, or undo it with `confed instance abort {}` if the server has not moved \
             anything yet",
            entry.id,
            entry.state.as_str(),
            entry.id,
            entry.id
        ));
    }
    if !matches!(
        command,
        Command::Status(_) | Command::Pull(_) | Command::Push(_)
    ) {
        return None;
    }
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

/// The agent guide (`CLAUDE.md`/`AGENTS.md`) describes the confed that wrote
/// it. After an upgrade an agent would follow obsolete rules, so every command
/// in the workspace says so until it is regenerated.
fn stale_guide_warning(ctx: &Context, command: &Command) -> Option<String> {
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

/// The same for an instance root: its own guide and every member's, named
/// in one warning, with the one command that rewrites them all.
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

fn run_in(mut ctx: Context, command: Command, views: Views) -> anyhow::Result<Output> {
    match &command {
        Command::Config(args) => return commands::config::run(&mut ctx, args, views.pick_page),
        Command::Status(args) if !args.fetch => return commands::status::run(&mut ctx, args),
        Command::Diff(args) if !args.remote && args.version.is_none() => {
            return commands::diff::run(&mut ctx, args)
        }
        Command::Resolve(args) => return commands::resolve::run(&mut ctx, args),
        Command::New(args) if !args.push => return commands::new::run(&mut ctx, args),
        Command::Log(args) if args.local => return commands::log::run_local(&mut ctx, args),
        Command::Mkdocs(args) => return commands::mkdocs::run(&mut ctx, args),
        Command::Tree(args) if !args.remote => return commands::tree::run(&mut ctx, args),
        Command::Mv(args) if !args.push => return commands::mv::run(&mut ctx, args),
        Command::Rm(args) if !args.push || args.dry_run => {
            return commands::rm::run(&mut ctx, args)
        }
        _ => {}
    }

    // The TUI owns its runtime: its event loop is synchronous (ADR-0013#d63)
    if matches!(command, Command::Tui) {
        return (views.tui)(ctx);
    }

    // The OS keyring blocks, so credentials are read outside the runtime (ADR-0013#d64)
    let mut prepared_instance = None;
    let prepared_init = match &command {
        Command::Init(args) => Some(commands::init::prepare(&mut ctx, args)?),
        Command::Clone(args) => Some(commands::clone::prepare(&mut ctx, args)?),
        Command::Instance(cmd) => {
            prepared_instance = Some(commands::instance::prepare(&mut ctx, cmd)?);
            None
        }
        Command::Admin(_) => {
            commands::admin::prepare(&mut ctx)?;
            None
        }
        _ => {
            // Only a command that will use a credential reads one (ADR-0013#d65)
            if needs_credentials(&command) {
                ctx.preload_credentials()?;
            }
            None
        }
    };

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .context("starting the async runtime")?;

    let graceful = stops_between_pages(&command);
    let output = runtime.block_on(async {
        watch_interrupts(graceful);
        dispatch(ctx, command, prepared_init, prepared_instance).await
    })?;
    if graceful && Interrupt::of_process().requested() {
        let mut output = output.warn(
            "interrupted: stopped after the page in hand; what is listed was done, and running \
             the command again finishes the rest",
        );
        output.exit = confed_core::ExitCode::Interrupted;
        return Ok(output);
    }
    Ok(output)
}

/// Whether `command` is sure to talk to the server. Adding attachments or
/// comment drafts without `--push` only writes files, and must work with no
/// credential at all.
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

/// Whether `command` runs through the engine's page loops, which look at
/// the interrupt flag between pages. Any other command has no point at
/// which to stop cleanly, so Ctrl-C ends it at once.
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

/// For a command that stops between pages, the first Ctrl-C asks it to
/// stop at the next page boundary, so no page file is left out of step with
/// what `.state.db` records for it; the second quits at once, for a command
/// stuck waiting. Any other command quits on the first.
fn watch_interrupts(graceful: bool) {
    tokio::spawn(async move {
        while tokio::signal::ctrl_c().await.is_ok() {
            if !graceful || Interrupt::of_process().requested() {
                eprintln!("confed: interrupted");
                std::process::exit(confed_core::ExitCode::Interrupted.as_i32());
            }
            Interrupt::of_process().request();
            eprintln!(
                "confed: stopping after the page in hand (press Ctrl-C again to quit at once)"
            );
        }
    });
}

async fn dispatch(
    mut ctx: Context,
    command: Command,
    prepared_init: Option<commands::init::InitInput>,
    prepared_instance: Option<commands::instance::Prepared>,
) -> anyhow::Result<Output> {
    match command {
        Command::Instance(cmd) => {
            commands::instance::run(
                &mut ctx,
                cmd,
                prepared_instance.expect("this command is always prepared"),
            )
            .await
        }
        Command::Init(args) => {
            commands::init::run(
                &mut ctx,
                &args,
                prepared_init.expect("this command is always prepared"),
            )
            .await
        }
        Command::Clone(args) => {
            commands::clone::run(
                &mut ctx,
                &args,
                prepared_init.expect("this command is always prepared"),
            )
            .await
        }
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
        Command::Open(args) => commands::open::run(&mut ctx, &args),
        Command::Search(args) => commands::search::run(&mut ctx, &args).await,
        Command::Spaces(args) => commands::spaces::run(&mut ctx, &args).await,
        Command::Space(args) => commands::space::run(&mut ctx, &args).await,
        Command::User(args) => commands::user::run(&mut ctx, &args).await,
        Command::Admin(args) => commands::admin::run(&mut ctx, &args).await,
        Command::Whoami(args) => commands::whoami::run(&mut ctx, &args).await,
        Command::Doctor(args) => commands::doctor::run(&mut ctx, &args).await,
        Command::Export(args) => commands::export::run(&mut ctx, &args),
        Command::Tree(args) => commands::tree::run_remote(&mut ctx, &args).await,
        Command::Config(_)
        | Command::Resolve(_)
        | Command::Version(_)
        | Command::Completion(_)
        | Command::Commands(_)
        | Command::Mkdocs(_)
        | Command::Tui => {
            unreachable!("handled before the runtime starts")
        }
    }
}

/// Logs go to stderr so `--json` on stdout stays parseable.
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
            assert_eq!(i32::from(code.as_u8()), code.as_i32());
        }
    }
}
