//! `confed fetch`, `confed pull` and `confed push`: the sync engine's outcomes as
//! text and JSON.

/// `confed fetch` — download the server's state without touching page files.
pub mod fetch {
    use crate::cli::FetchArgs;
    use crate::context::Context;
    use crate::output::{plural, Output};
    use confed_core::error::{ExitCode, Result};
    use confed_core::sync::FetchOptions;
    use std::fmt::Write;

    /// Fetch the pages `args` name, or all that changed. A page that fails is a
    /// warning, and the command then exits with `Partial`.
    ///
    /// # Errors
    ///
    /// `ConfedError::NotFound` when no such page is here, `ConfedError::State` when
    /// most of the space is suddenly gone, and whatever else the server answers.
    pub async fn run(ctx: &mut Context, args: &FetchArgs) -> Result<Output> {
        let client = ctx.build_client()?;
        let engine = ctx.engine(client)?;

        let pages = args
            .pages
            .iter()
            .map(|p| ctx.resolve_page(p))
            .collect::<Result<Vec<_>>>()?;

        let ws = ctx.workspace_mut()?;
        let _lock = ws.lock()?;
        let opts = FetchOptions {
            pages,
            since: args.since.clone(),
            allow_mass_delete: args.allow_mass_delete,
        };
        let outcome = engine.fetch(ws, &opts).await?;

        let style = &ctx.style;
        let mut human = String::new();
        let _ = writeln!(
            human,
            "Fetched {}, {} unchanged.",
            plural(outcome.fetched, "page", "pages"),
            outcome.unchanged
        );
        if outcome.from_cache > 0 {
            let _ = writeln!(
                human,
                "{}",
                style.dim(&format!(
                    "({} restored from the local cache without a request)",
                    plural(outcome.from_cache, "page", "pages")
                ))
            );
        }
        if outcome.resumed {
            let _ = writeln!(human, "{}", style.dim("(continued an interrupted fetch)"));
        }
        if !outcome.deleted_on_remote.is_empty() {
            let _ = writeln!(
                human,
                "{}",
                style.yellow(&format!(
                    "{} deleted on the server",
                    plural(outcome.deleted_on_remote.len(), "page", "pages")
                ))
            );
        }
        if outcome.attachments_refreshed > 0 {
            let _ = writeln!(
                human,
                "Listed the attachments of {} again; {} changed.",
                plural(
                    outcome.attachments_refreshed,
                    "unchanged page",
                    "unchanged pages"
                ),
                outcome.attachments_changed.len()
            );
        }
        if outcome.comments_refreshed > 0 {
            let _ = writeln!(
                human,
                "Read the comments of {} again; {} changed.",
                plural(
                    outcome.comments_refreshed,
                    "unchanged page",
                    "unchanged pages"
                ),
                outcome.comments_changed.len()
            );
        }
        if outcome.fetched > 0
            || !outcome.attachments_changed.is_empty()
            || !outcome.comments_changed.is_empty()
        {
            let _ = writeln!(
                human,
                "{}",
                style.dim("Run `confed pull` to write the changes to disk.")
            );
        }

        let failures = outcome.failed.len();
        let mut output = Output::from_result(&outcome, human);
        for failure in &outcome.failed {
            output = output.warn(format!("{}: {}", failure.page_id, failure.error));
        }
        output = output.warn_all(outcome.check_warnings());
        if failures > 0 {
            output.exit = ExitCode::Partial;
        }
        Ok(output)
    }
}

/// `confed pull` — fetch, and write what changed to page files.
pub mod pull {
    use crate::cli::PullArgs;
    use crate::commands::agent_docs;
    use crate::context::Context;
    use crate::output::{plural, Output, Style};
    use confed_core::error::{ExitCode, Result};
    use confed_core::sync::{PullOptions, PullOutcome};
    use std::fmt::Write;

    /// Pull the pages `args` name, or the whole space. Exits with `Conflict` when a
    /// merge left markers, else with `State` when local changes held a page back.
    ///
    /// # Errors
    ///
    /// `ConfedError::NotFound` when a path names no page, `ConfedError::State` when
    /// most of the space is suddenly gone, and whatever else the server answers or
    /// writing the files gives.
    pub async fn run(ctx: &mut Context, args: &PullArgs) -> Result<Output> {
        let client = ctx.build_client()?;
        let engine = ctx.engine(client.clone())?;

        let mut scope = ctx.workspace_paths(&args.paths);
        scope.extend(ctx.workspace_paths(&args.pages));

        let mut truncated = Vec::new();
        if let Some(label) = &args.label {
            let space = ctx.workspace()?.space_key()?;
            let cql = format!("space = \"{space}\" and label = \"{label}\"");
            let (ids, cut) = search_ids(&client, &cql).await?;
            scope.extend(ids);
            truncated.extend(cut.then(|| format!("--label {label}")));
        }
        if let Some(cql) = &args.cql {
            let (ids, cut) = search_ids(&client, cql).await?;
            scope.extend(ids);
            truncated.extend(cut.then(|| "--cql".to_string()));
        }
        // An empty scope means every page, which `--reset` would discard (ADR-0021#d142)
        if scope.is_empty() && (args.label.is_some() || args.cql.is_some()) {
            let outcome = PullOutcome {
                dry_run: args.dry_run,
                ..Default::default()
            };
            let human = format!(
                "{}\n",
                ctx.style.yellow("No page matches; nothing was pulled.")
            );
            return Ok(Output::from_result(&outcome, human)
                .warn("no page matches the --label or --cql filter; nothing was pulled"));
        }

        let opts = PullOptions {
            scope,
            no_fetch: args.no_fetch,
            force: args.force,
            no_merge: args.no_merge,
            reset: args.reset,
            dry_run: args.dry_run,
            with_attachments: !args.no_attachments,
            with_comments: !args.no_comments,
            allow_mass_delete: args.allow_mass_delete,
            report_blocked: true,
        };

        let ws = ctx.workspace_mut()?;
        let _lock = ws.lock()?;
        let outcome = engine.pull(ws, &opts).await?;

        let style = &ctx.style;
        let human = render(style, args.dry_run, &outcome);

        let skipped: Vec<String> = outcome
            .skipped_dirty
            .iter()
            .map(|b| format!("{}: {}", b.path, b.reason))
            .collect();
        let mut output = Output::from_result(&outcome, human)
            .warn_all(skipped)
            .warn_all(outcome.warnings.iter().cloned())
            .warn_all(truncated.iter().map(|filter| {
                format!(
                    "{filter} matched more than {SEARCH_LIMIT} pages; only the first \
                     {SEARCH_LIMIT} were pulled — narrow the filter, or pull without one"
                )
            }));
        if !args.dry_run {
            output = output.warn_all(agent_docs::sync_rules_after(ctx.workspace()?));
        }
        let has_conflicts = !outcome.conflicted.is_empty();
        if has_conflicts {
            output.exit = ExitCode::Conflict;
        }
        if !outcome.skipped_dirty.is_empty() && !args.force && !args.reset {
            let _ = writeln!(
                output.human,
                "\n{}\n{}",
                style.yellow(&format!(
                    "{} left as {} because of local changes.",
                    plural(outcome.skipped_dirty.len(), "page", "pages"),
                    if outcome.skipped_dirty.len() == 1 {
                        "it is"
                    } else {
                        "they are"
                    }
                )),
                style.dim(&confed_core::sync::blocked_hint(&outcome.skipped_dirty))
            );
            if !has_conflicts {
                output.exit = ExitCode::State;
            }
        }
        Ok(output)
    }

    fn render(style: &Style, dry_run: bool, outcome: &PullOutcome) -> String {
        let mut human = String::new();
        if dry_run {
            let _ = writeln!(human, "{}", style.dim("Dry run — nothing was written."));
        }

        for (label, pages) in [
            ("created", &outcome.created),
            ("updated", &outcome.updated),
            ("merged", &outcome.merged),
            ("deleted", &outcome.deleted),
        ] {
            for page in pages {
                let what = if page.ops.is_empty() {
                    String::new()
                } else {
                    style.dim(&format!("  ({})", page.ops.join(", ")))
                };
                let _ = writeln!(human, "  {:<8} {}{}", label, page.path, what);
            }
        }
        for moved in &outcome.moved {
            let _ = writeln!(human, "  {:<8} {} -> {}", "moved", moved.from, moved.to);
        }
        for page in &outcome.conflicted {
            let _ = writeln!(human, "  {} {}", style.red("conflict"), page.path);
        }
        for page in &outcome.discarded {
            let _ = writeln!(human, "  {} {}", style.yellow("discarded"), page.path);
        }

        if outcome.is_empty() {
            let _ = writeln!(human, "{}", style.green("Already up to date."));
        } else {
            let _ = writeln!(
                human,
                "\n{} created, {} updated, {} merged, {} deleted{}",
                outcome.created.len(),
                outcome.updated.len(),
                outcome.merged.len(),
                outcome.deleted.len(),
                match (outcome.attachments_downloaded, outcome.attachments_removed) {
                    (0, 0) => String::new(),
                    (downloaded, 0) => format!(", {downloaded} attachments"),
                    (downloaded, removed) =>
                        format!(", {downloaded} attachments ({removed} removed)"),
                }
            );
        }

        let conflicts = outcome.conflicted.len();
        if conflicts > 0 {
            let _ = writeln!(
                human,
                "\n{}",
                style.red(&format!(
                    "{} left conflict markers. Edit them, then run `confed resolve <page>`.",
                    plural(conflicts, "page", "pages")
                ))
            );
        }
        human
    }

    const SEARCH_LIMIT: usize = 10_000;

    async fn search_ids(
        client: &std::sync::Arc<dyn confed_api::ConfluenceClient>,
        cql: &str,
    ) -> Result<(Vec<String>, bool)> {
        // One more than the limit, so that a cut is reported, not silent (ADR-0021#d142)
        let mut ids: Vec<String> = client
            .search_cql(cql, SEARCH_LIMIT + 1)
            .await?
            .into_iter()
            .map(|r| r.page_id.0)
            .collect();
        let cut = ids.len() > SEARCH_LIMIT;
        ids.truncate(SEARCH_LIMIT);
        Ok((ids, cut))
    }
}

/// `confed push` — upload what changed in page files.
pub mod push {
    use crate::cli::PushArgs;
    use crate::commands::agent_docs;
    use crate::context::Context;
    use crate::output::{plural, Output, Style};
    use confed_core::error::{ConfedError, ExitCode, Result};
    use confed_core::sync::{PushOptions, PushOutcome, SyncEngine};
    use serde_json::json;
    use std::fmt::Write;

    /// Push the pages `args` name, or every local change. Exits with `State` for a
    /// page moved to another space by hand, `Partial` when a page failed, `Conflict`
    /// when one was held back because the server has moved on.
    ///
    /// # Errors
    ///
    /// `ConfedError::Usage` for `--interactive` without a terminal,
    /// `ConfedError::NotFound` when a path names no page, and whatever the server
    /// answers to the push as a whole.
    pub async fn run(ctx: &mut Context, args: &PushArgs) -> Result<Output> {
        let client = ctx.build_client()?;
        let engine = ctx.engine(client)?;

        let opts = PushOptions {
            scope: ctx.workspace_paths(&args.paths),
            dry_run: args.dry_run,
            allow_delete: args.allow_delete,
            allow_empty: args.allow_empty,
            allow_attachment_delete: args.allow_delete,
            message: args.message.clone(),
            with_attachments: !args.no_attachments,
            comments_only: false,
            show_storage: args.show_storage,
            with_comments: !args.no_comments,
            only_attachment: None,
        };

        if args.interactive && !args.dry_run {
            if let Some(stopped) = confirm_plan(ctx, &engine, &opts)? {
                return Ok(stopped);
            }
        }

        let ws = ctx.workspace_mut()?;
        let _lock = ws.lock()?;
        let outcome = engine.push(ws, &opts).await?;

        let human = render(&ctx.style, args.dry_run, &outcome);

        let mut output = Output::from_result(&outcome, human).warn_all(outcome.warnings.clone());
        if !args.dry_run {
            output = output.warn_all(agent_docs::sync_rules_after(ctx.workspace()?));
        }
        if !outcome.cross_space.is_empty() {
            output = output.with_errors(
                outcome
                    .cross_space
                    .iter()
                    .map(|blocked| crate::output::ErrorEntry {
                        code: ExitCode::State.name(),
                        kind: None,
                        message: format!("{}: {}", blocked.path, blocked.reason),
                        hint: Some(
                            "pages move between spaces only with `confed instance mv`, which \
                             keeps both workspaces in step; restore the page's parent_id"
                                .into(),
                        ),
                    })
                    .collect(),
            );
            output.exit = ExitCode::State;
        } else if !outcome.failed.is_empty() {
            output.exit = ExitCode::Partial;
        } else if outcome.skipped.iter().any(|s| s.kind.is_conflict()) {
            output.exit = ExitCode::Conflict;
        }
        Ok(output)
    }
    fn confirm_plan(
        ctx: &Context,
        engine: &SyncEngine,
        opts: &PushOptions,
    ) -> Result<Option<Output>> {
        if !ctx.is_interactive() {
            return Err(ConfedError::usage_with_hint(
                "--interactive needs a terminal",
                "drop --interactive, or use --dry-run to preview instead",
            ));
        }
        let plan = engine.plan_push(ctx.workspace()?, opts)?;
        if plan.is_empty() {
            return Ok(Some(Output::new(
                json!({"pushed": [], "created": [], "deleted": []}),
                "Nothing to push.\n",
            )));
        }
        for op in &plan.ops {
            if ctx.global.yes {
                continue;
            }
            let question = format!("{:?} {} ({})?", op.kind, op.path, op.ops.join(", "));
            if !crate::prompt::confirm(&question, true)? {
                return Ok(Some(Output::new(
                    json!({"cancelled": true}),
                    "Cancelled.\n",
                )));
            }
        }
        Ok(None)
    }

    fn render(style: &Style, dry_run: bool, outcome: &PushOutcome) -> String {
        let mut human = String::new();
        if dry_run {
            let _ = writeln!(human, "{}", style.dim("Dry run — nothing was uploaded."));
        }
        for page in &outcome.created {
            let _ = writeln!(human, "  {:<8} {}", "created", page.path);
        }
        for page in &outcome.pushed {
            let versions = match (page.from_version, page.to_version) {
                (Some(from), Some(to)) => style.dim(&format!("  (v{from} -> v{to})")),
                _ => String::new(),
            };
            let _ = writeln!(human, "  {:<8} {}{}", "updated", page.path, versions);
        }
        for page in &outcome.deleted {
            let _ = writeln!(human, "  {:<8} {}", "deleted", page.path);
        }
        for file in &outcome.attachments_uploaded {
            let _ = writeln!(human, "  {:<8} {}", "uploaded", file);
        }
        for file in &outcome.attachments_deleted {
            let _ = writeln!(human, "  {:<8} {}", "unlinked", file);
        }
        for skipped in &outcome.skipped {
            let _ = writeln!(
                human,
                "  {:<8} {} — {}",
                style.yellow("skipped"),
                skipped.path,
                skipped.reason
            );
        }
        for failure in &outcome.failed {
            let _ = writeln!(
                human,
                "  {:<8} {} — {}",
                style.red("failed"),
                failure.page_id,
                failure.error
            );
        }

        for (label, ids) in [
            ("comment", &outcome.comments_added),
            ("reply", &outcome.replies_added),
            ("resolved", &outcome.comments_resolved),
        ] {
            for id in ids {
                let _ = writeln!(human, "  {label:<8} {id}");
            }
        }
        for op in &outcome.comments_pending {
            let _ = writeln!(human, "  {:<8} {op}", "would");
        }
        for preview in &outcome.storage {
            let _ = writeln!(
                human,
                "\n{}",
                style.bold(&format!(
                    "--- {} ({}): {}",
                    preview.path, preview.page_id, preview.what
                ))
            );
            let _ = writeln!(human, "{}", preview.storage);
        }

        if !outcome.losses.is_empty() {
            let _ = writeln!(
                human,
                "\n{}",
                style.yellow("Regenerating these edited blocks drops:")
            );
            for loss in &outcome.losses {
                let _ = writeln!(
                    human,
                    "  {}:{}: {}",
                    loss.path,
                    loss.line,
                    loss.what.join(", ")
                );
            }
        }
        human.push_str(&totals(style, dry_run, outcome));
        human
    }

    fn totals(style: &Style, dry_run: bool, outcome: &PushOutcome) -> String {
        let total = outcome.created.len() + outcome.pushed.len() + outcome.deleted.len();
        let files = outcome.attachments_uploaded.len() + outcome.attachments_deleted.len();
        let comment_work = outcome.comments_added.len()
            + outcome.replies_added.len()
            + outcome.comments_resolved.len()
            + outcome.comments_pending.len();
        if total == 0
            && files == 0
            && comment_work == 0
            && outcome.skipped.is_empty()
            && outcome.failed.is_empty()
        {
            format!("{}\n", style.green("Nothing to push."))
        } else if !dry_run {
            let attachments = if files > 0 {
                format!(", {}", plural(files, "attachment", "attachments"))
            } else {
                String::new()
            };
            format!(
                "\n{} pushed{}.\n",
                plural(total, "page", "pages"),
                attachments
            )
        } else {
            String::new()
        }
    }
}
