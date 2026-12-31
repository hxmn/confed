//! Command-line surface. Flags here are documented in docs/commands.md.

use clap::builder::BoolishValueParser;
use clap::{Args, Parser, Subcommand};
use std::path::PathBuf;

/// The `confed` command line.
#[derive(Parser, Debug)]
#[command(
    name = "confed",
    version,
    long_version = crate::build::VERSION_TEXT.as_str(),
    about = "Offline-first Confluence editor: sync a space to Markdown files",
    long_about = "confed mirrors a Confluence space into Markdown files and moves changes \
                  between disk and server with a git-like command model.\n\n\
                  Every parameter resolves in this order: CLI flag, CONFED_* environment \
                  variable, stored config from `confed init`, then an interactive prompt \
                  (only when stdin is a terminal).",
    propagate_version = true,
    arg_required_else_help = true
)]
pub struct Cli {
    /// Questions about confed itself, asked without a command.
    #[command(flatten)]
    pub about: AboutArgs,

    /// The options every command takes.
    #[command(flatten)]
    pub global: GlobalArgs,

    /// What to do.
    #[command(subcommand)]
    pub command: Option<Command>,
}

/// Flags that ask about confed itself and stand in for a command.
#[derive(Args, Debug, Clone, Copy, Default)]
pub struct AboutArgs {
    /// Print the release notes of this version.
    #[arg(long)]
    pub changelog: bool,

    /// Print the release notes of every version.
    #[arg(long, conflicts_with = "changelog")]
    pub full_changelog: bool,

    /// Print the whole specification for agents: the rules of a workspace,
    /// then every command with its flags.
    #[arg(long, conflicts_with_all = ["changelog", "full_changelog"])]
    pub agents_help: bool,
}

/// The options every command takes.
#[derive(Args, Debug, Clone, Default)]
#[command(next_help_heading = "Global options")]
#[expect(clippy::struct_excessive_bools, reason = "each is one flag")]
pub struct GlobalArgs {
    /// Machine-readable output. Implies --non-interactive.
    #[arg(long, global = true, env = "CONFED_JSON", value_parser = BoolishValueParser::new())]
    pub json: bool,

    /// Never prompt; missing values fail with exit code 2.
    #[arg(long, global = true, env = "CONFED_NON_INTERACTIVE", value_parser = BoolishValueParser::new())]
    pub non_interactive: bool,

    /// Confluence base URL (Cloud: `https://site.atlassian.net/wiki`).
    #[arg(long, global = true, env = "CONFED_BASE_URL")]
    pub base_url: Option<String>,

    /// API token (Cloud) or Personal Access Token (Data Center).
    #[arg(long, global = true, env = "CONFED_TOKEN", hide_env_values = true)]
    pub token: Option<String>,

    /// Cloud account email, or Data Center username for basic auth.
    #[arg(long = "user", global = true, env = "CONFED_USERNAME")]
    pub username: Option<String>,

    /// Space key bound to this directory. `confed instance` commands take
    /// several (repeat it, or separate keys with commas) to limit themselves
    /// to those spaces.
    #[arg(
        long,
        global = true,
        env = "CONFED_SPACE",
        value_name = "KEY",
        value_delimiter = ','
    )]
    pub space: Vec<String>,

    /// Skip flavor auto-detection.
    #[arg(long, global = true, env = "CONFED_FLAVOR", value_parser = ["cloud", "dc", "datacenter"])]
    pub flavor: Option<String>,

    /// Maximum concurrent API requests.
    #[arg(long, global = true, env = "CONFED_CONCURRENCY")]
    pub concurrency: Option<usize>,

    /// Requests a second, at most, across all in flight; 0 for no limit.
    /// Default: about five on Cloud, no limit on Data Center.
    #[arg(long, global = true, env = "CONFED_RATE")]
    pub rate: Option<f64>,

    /// Run as if confed was started in this directory.
    #[arg(short = 'C', global = true, value_name = "DIR")]
    pub directory: Option<PathBuf>,

    /// Answer yes to confirmations (destructive operations are still listed).
    #[arg(long, short = 'y', global = true)]
    pub yes: bool,

    /// More detail on stderr; repeat for more.
    #[arg(long, short = 'v', global = true, action = clap::ArgAction::Count)]
    pub verbose: u8,

    /// Suppress non-essential output.
    #[arg(long, short = 'q', global = true, conflicts_with = "verbose")]
    pub quiet: bool,

    /// Do not show progress while long operations run.
    #[arg(long, global = true, env = "CONFED_SILENT", value_parser = BoolishValueParser::new())]
    pub silent: bool,

    /// Tracing filter, e.g. `confed::http=debug`.
    #[arg(long, global = true, env = "CONFED_LOG")]
    pub log: Option<String>,

    /// How progress is shown while long operations run: `auto` (a line on a
    /// terminal), `jsonl` (one JSON object per line on stderr, also under
    /// --json, for scripts that want to see a long pull move), or `none`.
    #[arg(long, global = true, env = "CONFED_PROGRESS", value_name = "MODE",
          value_parser = ["auto", "jsonl", "none"], default_value = "auto")]
    pub progress: String,

    /// Print only part of the JSON result: a dot path into `result`, `*` for
    /// every element (`'spaces.*.result.clean'`), `[field=value]` for the
    /// elements that match (`'permissions[subject.name=writers].operation'`),
    /// and `a,b` for several fields. Quote it: `*` and `[` are the shell's
    /// too. Implies --json.
    #[arg(long, global = true, value_name = "PATH")]
    pub select: Option<String>,
}

impl GlobalArgs {
    /// The `--space` a single-space command takes: the last one given.
    pub fn space_flag(&self) -> Option<&str> {
        self.space.last().map(String::as_str)
    }

    /// Prompting is possible only on a terminal, and never in machine modes.
    #[must_use]
    pub fn interactive(&self) -> bool {
        use std::io::IsTerminal;
        !self.json && !self.non_interactive && std::io::stdin().is_terminal()
    }
}

/// The commands.
#[derive(Subcommand, Debug)]
pub enum Command {
    /// Authenticate, bind this directory to a space, and create local state.
    Init(InitArgs),

    /// Init plus a first pull, in one step.
    Clone(CloneArgs),

    /// Download remote state into .state.db without touching working files.
    Fetch(FetchArgs),

    /// Fetch and materialize pages, attachments and comments into files.
    Pull(PullArgs),

    /// Upload local changes.
    Push(PushArgs),

    /// Summary of what changed locally and remotely.
    Status(StatusArgs),

    /// Show differences between base, local files and the server.
    Diff(DiffArgs),

    /// Finish a merge and clear the conflicted state.
    Resolve(ResolveArgs),

    /// Scaffold a new page.
    New(NewArgs),

    /// Rename, move, or reorder a page.
    Mv(MvArgs),

    /// Delete a page locally, and on the server at the next push.
    Rm(RmArgs),

    /// Manage a page's attachments.
    Attach(AttachArgs),

    /// Read and write page comments.
    #[command(subcommand)]
    Comment(CommentCommand),

    /// Version history of a page, or recent activity across the space.
    Log(LogArgs),

    /// Write an old version of a page into its file, as a local change to
    /// review and push.
    Restore(RestoreArgs),

    /// Open a page in the browser.
    Open(OpenArgs),

    /// Search the server with CQL or plain text.
    Search(SearchArgs),

    /// List spaces visible to you.
    Spaces(SpacesArgs),

    /// Create a space on the server. `confed instance create` also clones it
    /// into an instance root.
    #[command(subcommand)]
    Space(SpaceCommand),

    /// Find people, for writing mentions.
    #[command(subcommand)]
    User(UserCommand),

    /// Administer users, groups and space permissions. Needs an
    /// administrator's credential.
    #[command(subcommand)]
    Admin(AdminCommand),

    /// Show the authenticated user and instance capabilities.
    Whoami(WhoamiArgs),

    /// Inspect and change stored settings.
    Config(ConfigArgs),

    /// Check connectivity, credentials, and local state.
    Doctor(DoctorArgs),

    /// Export pages to another format.
    Export(ExportArgs),

    /// Generate an MkDocs site over the pulled Markdown.
    Mkdocs(MkdocsArgs),

    /// The space's pages as the server nests them, with ids and titles.
    Tree(TreeArgs),

    /// Report this build's versions, and what changed in it.
    Version(VersionArgs),

    /// Generate a shell completion script.
    Completion(CompletionArgs),

    /// Every command with its arguments and flags: the whole tree under
    /// --json, or the commands below the one named.
    Commands(CommandsArgs),

    /// Manage an instance root: one workspace per space of one Confluence,
    /// with a shared credential, commands that run across every space, and
    /// moves between spaces.
    #[command(subcommand, visible_alias = "i")]
    Instance(InstanceCommand),

    /// Browse the space, diff, resolve conflicts and sync, interactively.
    Tui,
}

impl Command {
    /// Name used in the JSON envelope.
    #[must_use]
    pub fn name(&self) -> &'static str {
        match self {
            Command::Init(_) => "init",
            Command::Clone(_) => "clone",
            Command::Fetch(_) => "fetch",
            Command::Pull(_) => "pull",
            Command::Push(_) => "push",
            Command::Status(_) => "status",
            Command::Diff(_) => "diff",
            Command::Resolve(_) => "resolve",
            Command::New(_) => "new",
            Command::Mv(_) => "mv",
            Command::Rm(_) => "rm",
            Command::Attach(_) => "attach",
            Command::Comment(_) => "comment",
            Command::Log(_) => "log",
            Command::Restore(_) => "restore",
            Command::Open(_) => "open",
            Command::Search(_) => "search",
            Command::Spaces(_) => "spaces",
            Command::Space(_) => "space",
            Command::User(_) => "user",
            Command::Admin(_) => "admin",
            Command::Whoami(_) => "whoami",
            Command::Config(_) => "config",
            Command::Doctor(_) => "doctor",
            Command::Export(_) => "export",
            Command::Mkdocs(_) => "mkdocs",
            Command::Tree(_) => "tree",
            Command::Version(_) => "version",
            Command::Completion(_) => "completion",
            Command::Commands(_) => "commands",
            Command::Instance(_) => "instance",
            Command::Tui => "tui",
        }
    }
}

/// Arguments of `confed init`.
#[derive(Args, Debug)]
pub struct InitArgs {
    /// Where to store credentials.
    #[arg(long, value_parser = ["keyring", "sqlite"])]
    pub credential_store: Option<String>,

    /// Do not generate CLAUDE.md and AGENTS.md.
    #[arg(long)]
    pub no_agent_docs: bool,

    /// Re-initialize a directory that is already bound to a space.
    #[arg(long)]
    pub force: bool,
}

/// Arguments of `confed clone`.
#[derive(Args, Debug)]
pub struct CloneArgs {
    /// Space key, or a Confluence space URL. With --all: the folder to clone
    /// the spaces into (defaults to the current one).
    #[arg(required_unless_present = "all")]
    pub source: Option<String>,

    /// Directory to create (defaults to the space key).
    // `directory` is already the id of -C (ADR-0013#d25)
    #[arg(id = "target", value_name = "DIRECTORY", conflicts_with = "all")]
    pub directory: Option<PathBuf>,

    /// Use the base URL, flavor and credential of this existing workspace.
    #[arg(long, value_name = "WORKSPACE")]
    pub from: Option<PathBuf>,

    /// Clone every space you can see, each into ROOT/KEY.
    #[arg(long)]
    pub all: bool,

    /// With --all: pull the spaces already cloned instead of skipping them.
    #[arg(long, requires = "all")]
    pub pull: bool,

    /// With --all: which kind of space to clone [default: global].
    #[arg(long = "type", value_name = "TYPE", value_parser = ["global", "personal"], requires = "all")]
    pub space_type: Option<String>,

    /// With --all: clone only this space, of either type. Repeatable.
    #[arg(long = "include", value_name = "KEY", requires = "all")]
    pub include: Vec<String>,

    /// Sync only this page and the pages below it: a page id, URL or title.
    /// Stored, so later fetches and pulls keep to it.
    #[arg(long, value_name = "PAGE", conflicts_with = "all")]
    pub root: Option<String>,

    /// Sync only the pages with this label. Stored, as --root is; with
    /// --root, the pages of the subtree that carry it.
    #[arg(long, value_name = "LABEL", conflicts_with = "all")]
    pub label: Option<String>,

    /// With --all: leave this space out. Repeatable, or comma-separated.
    #[arg(
        long = "exclude",
        value_name = "KEY",
        requires = "all",
        value_delimiter = ','
    )]
    pub exclude: Vec<String>,

    /// What `confed init` takes; `clone` begins with it.
    #[command(flatten)]
    pub init: InitArgs,
}

/// Arguments of `confed fetch`.
#[derive(Args, Debug)]
pub struct FetchArgs {
    /// Fetch only these pages (id or path).
    #[arg(long = "page", value_name = "PAGE")]
    pub pages: Vec<String>,

    /// Only pages modified at or after this RFC 3339 timestamp.
    #[arg(long)]
    pub since: Option<String>,

    /// Mark pages deleted even when the server says most of the space is
    /// gone (refused otherwise, exit 7).
    #[arg(long)]
    pub allow_mass_delete: bool,
}

/// Arguments of `confed pull`.
#[derive(Args, Debug)]
#[expect(clippy::struct_excessive_bools, reason = "each is one flag")]
pub struct PullArgs {
    /// Paths or globs to pull; default is the whole space.
    pub paths: Vec<String>,

    /// Pull only these pages by id.
    #[arg(long = "page", value_name = "ID")]
    pub pages: Vec<String>,

    /// Only pages carrying this label.
    #[arg(long)]
    pub label: Option<String>,

    /// Restrict with a CQL query.
    #[arg(long)]
    pub cql: Option<String>,

    /// Use the state already fetched.
    #[arg(long)]
    pub no_fetch: bool,

    /// Overwrite local changes.
    #[arg(long)]
    pub force: bool,

    /// Discard local changes and make every tracked page match the server
    /// again. Files that exist only locally are left alone.
    #[arg(long)]
    pub reset: bool,

    /// Do not merge diverged pages; stop instead.
    #[arg(long)]
    pub no_merge: bool,

    /// Report what would be written without writing it.
    #[arg(long)]
    pub dry_run: bool,

    /// Skip downloading attachments.
    #[arg(long)]
    pub no_attachments: bool,

    /// Skip writing comment sidecars.
    #[arg(long)]
    pub no_comments: bool,

    /// Mark pages deleted, and remove their files, even when the server says
    /// most of the space is gone (refused otherwise, exit 7).
    #[arg(long)]
    pub allow_mass_delete: bool,
}

/// Arguments of `confed push`.
#[derive(Args, Debug)]
#[expect(clippy::struct_excessive_bools, reason = "each is one flag")]
pub struct PushArgs {
    /// Paths or globs to push; default is everything with local changes.
    pub paths: Vec<String>,

    /// Show exactly what would be sent, without sending it.
    #[arg(long, visible_alias = "preview")]
    pub dry_run: bool,

    /// With --dry-run: show the storage each page body and comment would be
    /// sent as.
    #[arg(long, requires = "dry_run")]
    pub show_storage: bool,

    /// Confirm each page before uploading it.
    #[arg(long)]
    pub interactive: bool,

    /// Version comment recorded on the server.
    #[arg(long, short = 'm')]
    pub message: Option<String>,

    /// Delete pages on the server that were deleted locally.
    #[arg(long)]
    pub allow_delete: bool,

    /// Upload an empty file over an attachment that has content (held back
    /// otherwise).
    #[arg(long)]
    pub allow_empty: bool,

    /// Do not upload attachments.
    #[arg(long)]
    pub no_attachments: bool,

    /// Do not post comment drafts.
    #[arg(long)]
    pub no_comments: bool,
}

/// Arguments of `confed status`.
#[derive(Args, Debug)]
#[expect(clippy::struct_excessive_bools, reason = "each is one flag")]
pub struct StatusArgs {
    /// Refresh remote state first.
    #[arg(long)]
    pub fetch: bool,

    /// One line per page, machine-friendly.
    #[arg(long)]
    pub short: bool,

    /// Exit 10 when anything differs.
    #[arg(long)]
    pub exit_code: bool,

    /// Counts by state instead of every page; `changed` lists the first
    /// pages that differ.
    #[arg(long, conflicts_with = "short")]
    pub summary: bool,
}

/// Arguments of `confed tree`.
#[derive(Args, Debug)]
pub struct TreeArgs {
    /// The page whose subtree to show: a path, a page id or its URL
    /// [default: the whole space].
    pub page: Option<String>,

    /// How many levels below it; 1 lists its children only.
    #[arg(long, value_name = "N")]
    pub depth: Option<usize>,

    /// List the space on the server now, rather than as last fetched.
    #[arg(long)]
    pub remote: bool,
}

/// Arguments of `confed diff`.
#[derive(Args, Debug)]
// `--version N` is the page's version here, not confed's (ADR-0013#d26)
#[command(disable_version_flag = true)]
#[expect(clippy::struct_excessive_bools, reason = "each is one flag")]
pub struct DiffArgs {
    /// Paths or globs to diff.
    pub paths: Vec<String>,

    /// Compare local files against the fetched remote state.
    #[arg(long)]
    pub remote: bool,

    /// Show base, local and remote together.
    #[arg(long)]
    pub base: bool,

    /// Diff the Confluence markup that push would upload, rather than the Markdown.
    #[arg(long = "conf-format", visible_alias = "storage")]
    pub storage: bool,

    /// Summarize instead of showing hunks.
    #[arg(long)]
    pub stat: bool,

    /// List changed paths only.
    #[arg(long)]
    pub name_only: bool,

    /// Exit 10 when there are differences.
    #[arg(long)]
    pub exit_code: bool,

    /// Compare the file with this version of the page on the server, not
    /// with its base. Takes one page.
    #[arg(long, value_name = "N", conflicts_with_all = ["remote", "base", "storage"])]
    pub version: Option<u32>,
}

/// Arguments of `confed resolve`.
#[derive(Args, Debug)]
pub struct ResolveArgs {
    /// Pages to mark resolved.
    pub paths: Vec<String>,

    /// Discard the remote side.
    #[arg(long, conflicts_with = "theirs")]
    pub ours: bool,

    /// Discard the local side.
    #[arg(long)]
    pub theirs: bool,

    /// List unresolved conflicts.
    #[arg(long)]
    pub list: bool,
}

/// Arguments of `confed new`.
#[derive(Args, Debug)]
pub struct NewArgs {
    /// Path of the new page, e.g. "Runbooks/Database Failover".
    pub path: String,

    /// Page title (defaults to the filename).
    #[arg(long)]
    pub title: Option<String>,

    /// Labels to apply.
    #[arg(long = "label", value_name = "LABEL")]
    pub labels: Vec<String>,

    /// Start from this Markdown file.
    #[arg(long)]
    pub template: Option<PathBuf>,

    /// Create it on the server immediately.
    #[arg(long)]
    pub push: bool,
}

/// Arguments of `confed mv`.
#[derive(Args, Debug)]
pub struct MvArgs {
    /// Page to move (path or id).
    pub source: String,

    /// New path.
    pub destination: Option<String>,

    /// Place before this sibling.
    #[arg(long, conflicts_with_all = ["after", "position"])]
    pub before: Option<String>,

    /// Place after this sibling.
    #[arg(long, conflicts_with = "position")]
    pub after: Option<String>,

    /// Absolute position among siblings.
    #[arg(long)]
    pub position: Option<i64>,

    /// Also change the page title to match the new filename.
    #[arg(long)]
    pub rename_title: bool,

    /// Apply on the server immediately.
    #[arg(long)]
    pub push: bool,
}

/// Arguments of `confed rm`.
#[derive(Args, Debug)]
pub struct RmArgs {
    /// Pages to delete (paths or ids).
    pub paths: Vec<String>,

    /// Record the deletion but keep the local file.
    #[arg(long)]
    pub keep_local: bool,

    /// Delete on the server immediately (only the pages named).
    #[arg(long)]
    pub push: bool,

    /// Report what would be removed, and deleted on the server with --push,
    /// without changing anything.
    #[arg(long)]
    pub dry_run: bool,
}

/// Arguments of `confed attach`.
#[derive(Args, Debug)]
pub struct AttachArgs {
    /// Page to attach to (path or id).
    pub page: String,

    /// Files to attach.
    pub files: Vec<PathBuf>,

    /// List the page's attachments, as of the last fetch or pull.
    #[arg(long)]
    pub list: bool,

    /// List from the server instead of the local state.
    #[arg(long, requires = "list")]
    pub remote: bool,

    /// Remove an attachment by filename.
    #[arg(long = "rm", value_name = "FILENAME")]
    pub remove: Option<String>,

    /// Upload immediately; with --rm, delete on the server immediately.
    #[arg(long)]
    pub push: bool,
}

/// The commands under `confed comment`.
#[derive(Subcommand, Debug)]
pub enum CommentCommand {
    /// Show a page's comments, as of the last fetch (`checked_at` says when).
    List {
        /// Page whose comments to show (path or id).
        page: String,
        /// Only threads that are still open.
        #[arg(long)]
        unresolved: bool,
        /// Only comments on a piece of the text.
        #[arg(long)]
        inline: bool,
        /// Read the page's comments from the server first, and update
        /// comments.md and the marks in the page to match.
        #[arg(long)]
        refresh: bool,
    },
    /// Add a comment.
    Add {
        /// Page to comment on (path or id).
        page: String,
        /// The comment, as Markdown; asked for on a terminal when omitted.
        #[arg(long, short = 'm')]
        body: Option<String>,
        /// Anchor an inline comment to this text, as it reads on the page. The
        /// draft is written into the page body as a `<!--c new …-->` mark. Exit 6
        /// when the text is not on the page, 2 when it appears more than once
        /// and no --occurrence is given. On Data Center this uses the server's
        /// undocumented inline-comment API. The server wraps the text in a
        /// marker, in place or as a new page version; confed takes the change
        /// in either way, so the page stays unchanged locally.
        #[arg(long)]
        anchor: Option<String>,
        /// Which occurrence of the anchor text is meant, 1-based, when it
        /// appears more than once.
        #[arg(long, requires = "anchor")]
        occurrence: Option<usize>,
        /// Write the draft into the sidecar instead of the page body.
        #[arg(long)]
        sidecar: bool,
        /// Post it immediately.
        #[arg(long)]
        push: bool,
    },
    /// Reply to one or more comments with the same text.
    Reply {
        /// Comments to reply to, by id.
        #[arg(required = true, num_args = 1.., value_parser = comment_id)]
        comment_ids: Vec<String>,
        /// The reply, as Markdown.
        #[arg(long, short = 'm')]
        body: String,
        /// Post it immediately.
        #[arg(long)]
        push: bool,
    },
    /// Resolve threads, by id or every open one on a page. On Data Center,
    /// inline threads only.
    Resolve {
        /// Thread ids to resolve.
        #[arg(required_unless_present = "all", conflicts_with = "all", value_parser = comment_id)]
        comment_ids: Vec<String>,
        /// Resolve every open thread on this page (on Data Center, every open
        /// inline thread; page comments are listed as skipped).
        #[arg(long, value_name = "PAGE")]
        all: Option<String>,
        /// Resolve on the server immediately.
        #[arg(long)]
        push: bool,
    },
    /// Replace a posted comment's text on the server.
    Edit {
        /// Comment to change, by id.
        #[arg(value_parser = comment_id)]
        comment_id: String,
        /// The new text, as Markdown.
        #[arg(long, short = 'm')]
        body: String,
    },
    /// Delete posted comments on the server, with their replies. Asks first
    /// when interactive, unless --yes.
    Rm {
        /// Comments to delete, by id.
        #[arg(required = true, num_args = 1.., value_parser = comment_id)]
        comment_ids: Vec<String>,
    },
    /// Remove the inline-comment markers no comment claims — left in the page
    /// by deleted comments — keeping their text, as one new page version.
    PruneMarkers {
        /// Page to clean (path or id).
        page: String,
        /// List the markers that would go, and change nothing.
        #[arg(long)]
        dry_run: bool,
        /// Version comment recorded on the server.
        #[arg(long, short = 'm')]
        message: Option<String>,
    },
}

/// Arguments of `confed log`.
#[derive(Args, Debug)]
pub struct LogArgs {
    /// Page to inspect (path or id). Omit for recent activity across the space.
    pub page: Option<String>,

    /// How many versions (or, for the space, pages) to show.
    #[arg(long, default_value = "20")]
    pub limit: usize,

    /// Show confed's local sync log instead of server history.
    #[arg(long, conflicts_with = "show")]
    pub local: bool,

    /// Print this version of the page, as Markdown.
    #[arg(long, value_name = "N", requires = "page")]
    pub show: Option<u32>,
}

/// Arguments of `confed restore`.
#[derive(Args, Debug)]
// `--version N` is the page's version here, not confed's (ADR-0013#d26)
#[command(disable_version_flag = true)]
pub struct RestoreArgs {
    /// Page to restore (path or id).
    pub page: String,

    /// The version to bring back.
    #[arg(long, value_name = "N")]
    pub version: u32,

    /// Push the restored page right away, with a version comment naming N.
    #[arg(long)]
    pub push: bool,
}

/// Arguments of `confed open`.
#[derive(Args, Debug)]
pub struct OpenArgs {
    /// Page to open (path or id). Omit to open the space.
    pub page: Option<String>,

    /// Print the URL instead of launching a browser.
    #[arg(long)]
    pub print: bool,
}

/// Arguments of `confed search`.
#[derive(Args, Debug)]
pub struct SearchArgs {
    /// CQL query, or plain text.
    pub query: Vec<String>,

    /// How many results to show at most.
    #[arg(long, default_value = "25")]
    pub limit: usize,

    /// Search every space, not just this one.
    #[arg(long)]
    pub all_spaces: bool,
}

/// The commands under `confed user`.
#[derive(Subcommand, Debug)]
pub enum UserCommand {
    /// People whose name matches: username, userkey, account id, and the
    /// mention to paste into a page or comment.
    Search {
        /// The name to look for, or a part of it.
        query: String,
        /// How many people to show at most.
        #[arg(long, default_value = "10")]
        limit: usize,
    },
}

/// The commands under `confed admin`.
#[derive(Subcommand, Debug)]
pub enum AdminCommand {
    /// Create, change, disable and delete users. Data Center only: Cloud
    /// accounts belong to the Atlassian organization.
    #[command(subcommand)]
    User(AdminUserCommand),
    /// List, create and delete groups, and change who is in them.
    #[command(subcommand)]
    Group(AdminGroupCommand),
    /// Who may do what in a space: permissions, or roles on a Cloud site that
    /// uses them. The space is `KEY:` or --space, else the workspace's.
    #[command(subcommand)]
    Perms(AdminPermsCommand),
}

impl AdminCommand {
    /// `group.create`, for the JSON result.
    #[must_use]
    pub fn action(&self) -> &'static str {
        match self {
            AdminCommand::User(c) => match c {
                AdminUserCommand::Create { .. } => "user.create",
                AdminUserCommand::Update { .. } => "user.update",
                AdminUserCommand::Disable { .. } => "user.disable",
                AdminUserCommand::Enable { .. } => "user.enable",
                AdminUserCommand::Delete { .. } => "user.delete",
                AdminUserCommand::Groups { .. } => "user.groups",
            },
            AdminCommand::Group(c) => match c {
                AdminGroupCommand::List { .. } => "group.list",
                AdminGroupCommand::Create { .. } => "group.create",
                AdminGroupCommand::Delete { .. } => "group.delete",
                AdminGroupCommand::Members { .. } => "group.members",
                AdminGroupCommand::Add { .. } => "group.add",
                AdminGroupCommand::Remove { .. } => "group.remove",
            },
            AdminCommand::Perms(c) => match c {
                AdminPermsCommand::List { .. } => "perms.list",
                AdminPermsCommand::Roles { .. } => "perms.roles",
                AdminPermsCommand::Grant { .. } => "perms.grant",
                AdminPermsCommand::Revoke { .. } => "perms.revoke",
                AdminPermsCommand::Copy { .. } => "perms.copy",
            },
        }
    }
}

/// The commands under `confed admin user`.
#[derive(Subcommand, Debug)]
pub enum AdminUserCommand {
    /// Create a user. The password is read from stdin with --password-stdin,
    /// asked for on a terminal, or, with --notify, set by the user from an
    /// e-mailed link.
    Create {
        /// Name the user signs in with.
        username: String,
        /// Name shown to people.
        #[arg(long)]
        full_name: String,
        /// E-mail address.
        #[arg(long)]
        email: String,
        /// Read the password from the first line of stdin.
        #[arg(long, conflicts_with = "notify")]
        password_stdin: bool,
        /// Send no password: e-mail the user a link to set one.
        #[arg(long)]
        notify: bool,
        /// Say what would be done, and send nothing that changes the server.
        #[arg(long)]
        dry_run: bool,
    },
    /// Change a user's full name or e-mail address.
    #[command(group = clap::ArgGroup::new("change").required(true).multiple(true).args(["full_name", "email"]))]
    Update {
        /// User to change, by username.
        username: String,
        /// New name shown to people.
        #[arg(long)]
        full_name: Option<String>,
        /// New e-mail address.
        #[arg(long)]
        email: Option<String>,
        /// Say what would be done, and send nothing that changes the server.
        #[arg(long)]
        dry_run: bool,
    },
    /// Stop a user signing in. Their content and history stay.
    Disable {
        /// User to disable, by username.
        username: String,
        /// Say what would be done, and send nothing that changes the server.
        #[arg(long)]
        dry_run: bool,
    },
    /// Let a disabled user sign in again.
    Enable {
        /// User to enable, by username.
        username: String,
        /// Say what would be done, and send nothing that changes the server.
        #[arg(long)]
        dry_run: bool,
    },
    /// Delete a user. Asks first when interactive, unless --yes.
    Delete {
        /// User to delete, by username.
        username: String,
        /// Say what would be done, and send nothing that changes the server.
        #[arg(long)]
        dry_run: bool,
    },
    /// The groups a user is in: by username on Data Center, account id on Cloud.
    Groups {
        /// User whose groups to list: username on Data Center, account id on Cloud.
        user: String,
    },
}

/// The commands under `confed admin group`.
#[derive(Subcommand, Debug)]
pub enum AdminGroupCommand {
    /// Every group, or those whose name contains --match.
    List {
        /// Only groups whose name contains this, in any letter case.
        #[arg(long = "match", value_name = "TEXT")]
        matching: Option<String>,
        /// How many groups to show at most.
        #[arg(long)]
        limit: Option<usize>,
    },
    /// Create a group, empty or with the members of another.
    Create {
        /// Name of the new group.
        name: String,
        /// Add everybody who is in this group to the new one.
        #[arg(long, value_name = "GROUP")]
        members_from: Option<String>,
        /// Say what would be done, and send nothing that changes the server.
        #[arg(long)]
        dry_run: bool,
    },
    /// Delete a group (its members stay). Asks first when interactive, unless --yes.
    Delete {
        /// Group to delete, by name.
        name: String,
        /// Say what would be done, and send nothing that changes the server.
        #[arg(long)]
        dry_run: bool,
    },
    /// Who is in a group.
    Members {
        /// Group whose members to list, by name.
        name: String,
        /// How many members to show at most.
        #[arg(long)]
        limit: Option<usize>,
    },
    /// Add users to a group: usernames on Data Center, account ids on Cloud.
    Add {
        /// Group to add to, by name.
        group: String,
        /// Users to add: username on Data Center, account id on Cloud.
        #[arg(required_unless_present = "members_from", num_args = 1..)]
        users: Vec<String>,
        /// Add everybody who is in this group, too.
        #[arg(long, value_name = "GROUP")]
        members_from: Option<String>,
        /// Say what would be done, and send nothing that changes the server.
        #[arg(long)]
        dry_run: bool,
    },
    /// Remove users from a group.
    Remove {
        /// Group to remove from, by name.
        group: String,
        /// Users to remove: username on Data Center, account id on Cloud.
        #[arg(required = true, num_args = 1..)]
        users: Vec<String>,
        /// Say what would be done, and send nothing that changes the server.
        #[arg(long)]
        dry_run: bool,
    },
}

/// The commands under `confed admin perms`.
#[derive(Subcommand, Debug)]
pub enum AdminPermsCommand {
    /// Every permission granted in the space, and on a Cloud site with roles,
    /// every role assigned.
    List {
        /// The space, as `KEY:` or a space URL [default: --space, else the
        /// workspace's].
        #[arg(value_name = "KEY:")]
        target: Option<String>,
        /// Only what this subject holds: `group:NAME`, `user:NAME` or
        /// `anonymous`.
        #[arg(long = "subject", value_name = "SUBJECT")]
        only: Option<String>,
        /// One entry per subject, with all its operations, as `subjects`,
        /// instead of one per permission.
        #[arg(long)]
        compact: bool,
    },
    /// The roles a Cloud space can assign.
    Roles {
        /// The space, as `KEY:` or a space URL [default: --space, else the
        /// workspace's].
        #[arg(value_name = "KEY:")]
        target: Option<String>,
    },
    /// Grant operations (--op), or assign a role (--role), to `group:NAME`,
    /// `user:NAME` or `anonymous`.
    #[command(group = clap::ArgGroup::new("what").required(true).args(["ops", "role"]))]
    Grant {
        /// `group:NAME`, `user:NAME` (username on Data Center, account id on
        /// Cloud) or `anonymous`.
        subject: String,
        /// The space, as `KEY:` or a space URL [default: --space, else the
        /// workspace's].
        #[arg(value_name = "KEY:")]
        target: Option<String>,
        /// Operations as target:key, e.g. space:read,page:create. Repeatable.
        #[arg(long = "op", value_name = "TARGET:KEY", value_delimiter = ',')]
        ops: Vec<String>,
        /// A role, by name or id (Cloud sites with roles).
        #[arg(long)]
        role: Option<String>,
        /// Say what would be done, and send nothing that changes the server.
        #[arg(long)]
        dry_run: bool,
    },
    /// Revoke operations (--op), or take the subject's role away (--role).
    /// Asks first when interactive, unless --yes.
    #[command(group = clap::ArgGroup::new("what").required(true).args(["ops", "role"]))]
    Revoke {
        /// `group:NAME`, `user:NAME` (username on Data Center, account id on Cloud) or
        /// `anonymous`.
        subject: String,
        /// The space, as `KEY:` or a space URL [default: --space, else the
        /// workspace's].
        #[arg(value_name = "KEY:")]
        target: Option<String>,
        /// Operations as target:key, e.g. space:read,page:create. Repeatable.
        #[arg(long = "op", value_name = "TARGET:KEY", value_delimiter = ',')]
        ops: Vec<String>,
        /// Take away the subject's role (Cloud sites with roles).
        #[arg(long)]
        role: bool,
        /// Say what would be done, and send nothing that changes the server.
        #[arg(long)]
        dry_run: bool,
    },
    /// Grant in one space what subjects hold in another: every subject's
    /// permissions (and role, on a Cloud site with roles), or one subject's
    /// with --subject, to itself or to the subject --as names. Nothing is
    /// revoked: what the destination grants already stays.
    Copy {
        /// The space to read: a key, `KEY:` or a space URL.
        #[arg(long, value_name = "KEY")]
        from: String,
        /// The space to grant in.
        #[arg(long, value_name = "KEY")]
        to: String,
        /// Copy only what this subject holds: `group:NAME`, `user:NAME` or
        /// `anonymous` [default: every subject].
        #[arg(long = "subject", value_name = "SUBJECT")]
        only: Option<String>,
        /// Grant it to this subject instead of the one it was read from.
        #[arg(long = "as", value_name = "SUBJECT", requires = "only")]
        grantee: Option<String>,
        /// Say what would be granted, and send nothing that changes the server.
        #[arg(long)]
        dry_run: bool,
    },
}

/// Arguments of `confed spaces`.
#[derive(Args, Debug)]
pub struct SpacesArgs {
    /// How many spaces to list. `confed clone --all` takes every one.
    #[arg(long, default_value = "50")]
    pub limit: usize,
}

/// The commands under `confed space`.
#[derive(Subcommand, Debug)]
pub enum SpaceCommand {
    /// Create a space, with its home page, and nothing else: no workspace is
    /// made (`confed clone KEY` makes one).
    Create(SpaceCreateArgs),
}

impl SpaceCommand {
    /// The name of the command, for the JSON result.
    #[must_use]
    pub fn action(&self) -> &'static str {
        match self {
            SpaceCommand::Create(_) => "create",
        }
    }
}

/// Arguments of `confed space create`.
#[derive(Args, Debug, Clone)]
pub struct SpaceCreateArgs {
    /// The new space's key: uppercase letters A-Z and digits, up to 255.
    #[arg(value_name = "KEY")]
    pub key: String,

    /// The space's name. Asked for on a terminal; required otherwise.
    #[arg(long)]
    pub name: Option<String>,

    /// A plain-text description.
    #[arg(long)]
    pub description: Option<String>,

    /// Only you can see the space.
    #[arg(long)]
    pub private: bool,

    /// Check the key is free and that you may create spaces, then say what
    /// would be done, changing nothing.
    #[arg(long)]
    pub dry_run: bool,
}

/// Arguments of `confed config`.
#[derive(Args, Debug)]
#[expect(clippy::struct_excessive_bools, reason = "each is one flag")]
pub struct ConfigArgs {
    /// Show every resolved value and where it came from.
    #[arg(long)]
    pub list: bool,

    /// With `--set base_url`: store a server other than the session's.
    #[arg(long)]
    pub force: bool,

    /// Read one value.
    #[arg(long, value_name = "KEY")]
    pub get: Option<String>,

    /// Write one value. `--set rules_page_id` with no value opens a page picker.
    #[arg(long, num_args = 1..=2, value_names = ["KEY", "VALUE"])]
    pub set: Vec<String>,

    /// Remove one value.
    #[arg(long, value_name = "KEY")]
    pub unset: Option<String>,

    /// Keep the credential in .session.db (mode 0600) so reading it never
    /// prompts for a keychain password.
    #[arg(long, conflicts_with = "force_keychain")]
    pub no_keychain: bool,

    /// Move the credential back into the OS keychain.
    #[arg(long)]
    pub force_keychain: bool,
}

/// Arguments of `confed doctor`.
#[derive(Args, Debug, Default)]
pub struct DoctorArgs {
    /// Apply the safe fixes (.gitignore, agent docs).
    #[arg(long)]
    pub fix: bool,

    /// Skip the checks that ask the server.
    #[arg(long)]
    pub offline: bool,

    /// Also ask whether the server can move pages between spaces. This sends
    /// a move request for one of this workspace's pages, under a target that
    /// cannot exist: nothing moves, but it is a write request against a real
    /// page, so it is only sent when asked for.
    #[arg(long, conflicts_with = "offline")]
    pub probe_move: bool,
}

/// Arguments of `confed whoami`.
#[derive(Args, Debug, Default)]
pub struct WhoamiArgs {
    /// Also ask whether the server can move pages between spaces (see
    /// `confed doctor --probe-move`).
    #[arg(long)]
    pub probe_move: bool,
}

/// Arguments of `confed export`.
#[derive(Args, Debug)]
pub struct ExportArgs {
    /// Paths or globs to export.
    pub paths: Vec<String>,

    /// Format to write.
    #[arg(long, default_value = "html", value_parser = ["html", "storage"])]
    pub format: String,

    /// Folder to write into.
    #[arg(long, default_value = "export")]
    pub out: PathBuf,
}

/// Arguments of `confed mkdocs`.
#[derive(Args, Debug)]
pub struct MkdocsArgs {
    /// Site title. Defaults to the space name.
    #[arg(long)]
    pub site_name: Option<String>,

    /// Overwrite files that are already there, which is how the navigation is
    /// refreshed after pages change.
    #[arg(long)]
    pub force: bool,
}

/// Arguments of `confed version`.
#[derive(Args, Debug)]
pub struct VersionArgs {
    /// Print the release notes for this build, not just its version numbers.
    #[arg(long)]
    pub changelog: bool,

    /// With --changelog, print every release newer than this version — what an
    /// upgrade from it brought.
    #[arg(long, value_name = "VERSION", requires = "changelog")]
    pub since: Option<String>,
}

/// The commands under `confed instance`.
#[derive(Subcommand, Debug)]
pub enum InstanceCommand {
    /// Create an instance root and authenticate once, for every space in it.
    Init(InstanceInitArgs),

    /// Make the folder holding your workspaces an instance root: register
    /// them, and optionally share one credential between them.
    Adopt(InstanceAdoptArgs),

    /// The registered workspaces, and with --remote the server's spaces
    /// beside them.
    Spaces(InstanceSpacesArgs),

    /// Clone the spaces that are not cloned yet, in parallel, into ROOT/KEY.
    Clone(InstanceCloneArgs),

    /// Create a space on the server and clone it into ROOT/KEY.
    Create(InstanceCreateArgs),

    /// Register one space's workspace.
    Add(InstanceAddArgs),

    /// Unregister one space. Its files stay unless --delete-files.
    Remove(InstanceRemoveArgs),

    /// `status` in every registered space.
    Status(InstanceStatusArgs),

    /// `fetch` in every registered space.
    Fetch(InstanceFetchArgs),

    /// `pull` in every registered space.
    Pull(InstancePullArgs),

    /// `push` in every registered space, after showing all of it.
    Push(InstancePushArgs),

    /// `doctor` in every registered space, and the checks that span them.
    Doctor(InstanceDoctorArgs),

    /// Move a page, with the pages under it, to another space.
    Mv(InstanceMvArgs),

    /// Where pages are: their space, workspace, file, state and versions.
    Locate(InstanceLocateArgs),

    /// The pages under a page, or a whole space, with ids and titles.
    Tree(InstanceTreeArgs),

    /// Search every registered space with CQL or plain text.
    Search(InstanceSearchArgs),

    /// Finish a move between spaces that was interrupted.
    Resume(InstanceJournalArgs),

    /// Roll back a move between spaces that stopped before the server moved
    /// anything.
    Abort(InstanceJournalArgs),

    /// List the moves between spaces the journal holds, or discard one that
    /// neither resume nor abort can finish.
    Journal(InstanceJournalListArgs),
}

impl InstanceCommand {
    /// The name of the command, for the JSON result.
    #[must_use]
    pub fn name(&self) -> &'static str {
        match self {
            InstanceCommand::Init(_) => "init",
            InstanceCommand::Adopt(_) => "adopt",
            InstanceCommand::Spaces(_) => "spaces",
            InstanceCommand::Clone(_) => "clone",
            InstanceCommand::Create(_) => "create",
            InstanceCommand::Add(_) => "add",
            InstanceCommand::Remove(_) => "remove",
            InstanceCommand::Status(_) => "status",
            InstanceCommand::Fetch(_) => "fetch",
            InstanceCommand::Pull(_) => "pull",
            InstanceCommand::Push(_) => "push",
            InstanceCommand::Doctor(_) => "doctor",
            InstanceCommand::Mv(_) => "mv",
            InstanceCommand::Locate(_) => "locate",
            InstanceCommand::Tree(_) => "tree",
            InstanceCommand::Search(_) => "search",
            InstanceCommand::Resume(_) => "resume",
            InstanceCommand::Abort(_) => "abort",
            InstanceCommand::Journal(_) => "journal",
        }
    }
}

/// Arguments of `confed instance init`.
#[derive(Args, Debug)]
pub struct InstanceInitArgs {
    /// The root to create (defaults to the current directory).
    #[arg(value_name = "DIR")]
    pub root: Option<PathBuf>,

    /// Where to store the shared credential.
    #[arg(long, value_parser = ["keyring", "sqlite"])]
    pub credential_store: Option<String>,

    /// Do not generate CLAUDE.md and AGENTS.md.
    #[arg(long)]
    pub no_agent_docs: bool,
}

/// Arguments of `confed instance adopt`.
#[derive(Args, Debug)]
pub struct InstanceAdoptArgs {
    /// Workspaces to register, below the current directory (default: every
    /// workspace directly inside it).
    #[arg(value_name = "DIR")]
    pub dirs: Vec<PathBuf>,

    /// Keep one credential in the root for every workspace, after checking it
    /// works, and remove each workspace's own.
    #[arg(long)]
    pub move_credentials: bool,

    /// Where to store the shared credential [default: where the first
    /// workspace keeps its own].
    #[arg(long, value_parser = ["keyring", "sqlite"])]
    pub credential_store: Option<String>,

    /// Report what would be registered and moved, changing nothing.
    #[arg(long)]
    pub dry_run: bool,

    /// Do not generate CLAUDE.md and AGENTS.md.
    #[arg(long)]
    pub no_agent_docs: bool,
}

/// Arguments of `confed instance spaces`.
#[derive(Args, Debug)]
pub struct InstanceSpacesArgs {
    /// Also list the server's spaces, marking those not cloned.
    #[arg(long)]
    pub remote: bool,

    /// With --remote: only spaces of this type.
    #[arg(long = "type", value_name = "TYPE", value_parser = ["global", "personal"])]
    pub space_type: Option<String>,

    /// With --remote: only spaces with this status [default: current].
    #[arg(long, value_parser = ["current", "archived"])]
    pub status: Option<String>,
}

/// Arguments of `confed instance clone`.
#[derive(Args, Debug)]
#[expect(clippy::struct_excessive_bools, reason = "each is one flag")]
pub struct InstanceCloneArgs {
    /// Spaces to clone. Without any, --all is needed.
    #[arg(value_name = "KEY", required_unless_present = "all")]
    pub keys: Vec<String>,

    /// Every space you can see, of --type.
    #[arg(long, conflicts_with = "keys")]
    pub all: bool,

    /// Leave this space out. Repeatable, or comma-separated.
    #[arg(long, value_name = "KEY", value_delimiter = ',')]
    pub exclude: Vec<String>,

    /// With --all: which kind of space [default: global]. A personal space
    /// is cloned into `@` and its owner's username.
    #[arg(long = "type", value_name = "TYPE", value_parser = ["global", "personal"])]
    pub space_type: Option<String>,

    /// With --all: archived spaces too.
    #[arg(long)]
    pub include_archived: bool,

    /// Initialize a space again even when it is already cloned.
    #[arg(long)]
    pub force: bool,

    /// Report what would be cloned, changing nothing.
    #[arg(long)]
    pub dry_run: bool,

    /// Do not generate CLAUDE.md and AGENTS.md in the new workspaces.
    #[arg(long)]
    pub no_agent_docs: bool,

    /// Skip downloading attachments.
    #[arg(long)]
    pub no_attachments: bool,

    /// Skip writing comment sidecars.
    #[arg(long)]
    pub no_comments: bool,
}

/// Arguments of `confed instance create`.
#[derive(Args, Debug)]
pub struct InstanceCreateArgs {
    /// What `confed space create` takes.
    #[command(flatten)]
    pub space: SpaceCreateArgs,

    /// Only create the space; `confed instance clone KEY` clones it later.
    #[arg(long)]
    pub no_clone: bool,

    /// Grant in the new space what every subject holds in this one, as
    /// `confed admin perms copy` does. Nothing the new space grants by
    /// default is taken away.
    #[arg(long, value_name = "KEY")]
    pub permissions_from: Option<String>,

    /// With --permissions-from: grant what OLD holds there to NEW instead,
    /// written `group:OLD=group:NEW`. Repeatable.
    #[arg(long = "map", value_name = "OLD=NEW", requires = "permissions_from")]
    pub map: Vec<String>,

    /// With --map: create a group NEW names that does not exist yet, with
    /// the members of the group OLD.
    #[arg(long, requires = "map")]
    pub create_groups: bool,

    /// Do not generate CLAUDE.md and AGENTS.md in the new workspace.
    #[arg(long)]
    pub no_agent_docs: bool,
}

/// Arguments of `confed instance add`.
#[derive(Args, Debug)]
pub struct InstanceAddArgs {
    /// The space key.
    pub key: String,

    /// Its workspace, relative to the root. Defaults to the key (`@` and the
    /// id for a personal space).
    #[arg(value_name = "DIR")]
    pub dir: Option<PathBuf>,

    /// Point a space already registered at another directory.
    #[arg(long)]
    pub force: bool,
}

/// Arguments of `confed instance remove`.
#[derive(Args, Debug)]
pub struct InstanceRemoveArgs {
    /// Space to remove, by key.
    pub key: String,

    /// Delete the workspace's files too. Refused while it has local changes.
    #[arg(long)]
    pub delete_files: bool,
}

/// Arguments of `confed instance status`.
#[derive(Args, Debug)]
#[expect(clippy::struct_excessive_bools, reason = "each is one flag")]
pub struct InstanceStatusArgs {
    /// Refresh remote state first.
    #[arg(long)]
    pub fetch: bool,

    /// One line per page, machine-friendly, in each space.
    #[arg(long)]
    pub short: bool,

    /// Exit 10 when anything differs in any space.
    #[arg(long)]
    pub exit_code: bool,

    /// Counts by state per space instead of every page.
    #[arg(long, conflicts_with = "short")]
    pub summary: bool,
}

/// Arguments of `confed instance locate`.
#[derive(Args, Debug)]
pub struct InstanceLocateArgs {
    /// Pages to find: paths from here, KEY:path, page ids or Confluence URLs.
    #[arg(required = true, value_name = "PAGE")]
    pub pages: Vec<String>,

    /// Also ask the server: pages not pulled anywhere yet, and current versions.
    #[arg(long)]
    pub remote: bool,
}

/// Arguments of `confed instance tree`.
#[derive(Args, Debug)]
pub struct InstanceTreeArgs {
    /// The page whose subtree to show, or `KEY:` (or a space URL) for a whole space.
    pub page: String,

    /// How many levels below it; 1 lists its children only.
    #[arg(long, value_name = "N")]
    pub depth: Option<usize>,

    /// List the space on the server now, rather than as last fetched.
    #[arg(long)]
    pub remote: bool,
}

/// Arguments of `confed instance fetch`.
#[derive(Args, Debug)]
pub struct InstanceFetchArgs {
    /// Only pages modified at or after this RFC 3339 timestamp.
    #[arg(long)]
    pub since: Option<String>,
}

/// Arguments of `confed instance pull`.
#[derive(Args, Debug)]
#[expect(clippy::struct_excessive_bools, reason = "each is one flag")]
pub struct InstancePullArgs {
    /// Use the state already fetched.
    #[arg(long)]
    pub no_fetch: bool,

    /// Do not merge diverged pages; stop instead.
    #[arg(long)]
    pub no_merge: bool,

    /// Report what would be written without writing it.
    #[arg(long)]
    pub dry_run: bool,

    /// Skip downloading attachments.
    #[arg(long)]
    pub no_attachments: bool,

    /// Skip writing comment sidecars.
    #[arg(long)]
    pub no_comments: bool,
}

/// Arguments of `confed instance push`.
#[derive(Args, Debug)]
#[expect(clippy::struct_excessive_bools, reason = "each is one flag")]
pub struct InstancePushArgs {
    /// Version comment recorded on the server. Required.
    #[arg(long, short = 'm')]
    pub message: Option<String>,

    /// Show what every space would send, without sending it.
    #[arg(long, visible_alias = "preview")]
    pub dry_run: bool,

    /// Delete pages on the server that were deleted locally.
    #[arg(long)]
    pub allow_delete: bool,

    /// Do not upload attachments.
    #[arg(long)]
    pub no_attachments: bool,

    /// Do not post comment drafts.
    #[arg(long)]
    pub no_comments: bool,
}

/// Arguments of `confed instance doctor`.
#[derive(Args, Debug)]
pub struct InstanceDoctorArgs {
    /// Apply the safe fixes (.gitignore, agent docs) in the root and every space.
    #[arg(long)]
    pub fix: bool,

    /// Ask the server nothing, in the root or in any space.
    #[arg(long)]
    pub offline: bool,

    /// Also ask whether the server can move pages between spaces, about one
    /// registered page (see `confed doctor --probe-move`).
    #[arg(long, conflicts_with = "offline")]
    pub probe_move: bool,
}

/// Arguments of `confed instance mv`.
#[derive(Args, Debug)]
#[expect(clippy::struct_excessive_bools, reason = "each is one flag")]
pub struct InstanceMvArgs {
    /// The pages to move, then where to: `SOURCE… DEST`. A page is a path
    /// from here, KEY:path, a page id or its Confluence URL. The destination
    /// is an existing page (it becomes the parent), `KEY:` (or a space URL)
    /// for the top of that space, under its home page, or a new path, which
    /// also renames the one page moved there. Every source moves with the
    /// pages under it, in one plan.
    #[arg(required = true, value_name = "PAGE")]
    pub pages: Vec<String>,

    /// Move every page directly under this one, each with its subtree, in
    /// their order: a page, or `KEY:` (or a space URL) for every page under
    /// that space's home page. Then only the destination is given.
    #[arg(long, value_name = "PAGE")]
    pub children_of: Option<String>,

    /// Place it before this page of the destination.
    #[arg(long, conflicts_with_all = ["after", "position", "root"])]
    pub before: Option<String>,

    /// Place it after this page of the destination.
    #[arg(long, conflicts_with_all = ["position", "root"])]
    pub after: Option<String>,

    /// Its position among its new siblings, from 0.
    #[arg(long, conflicts_with = "root")]
    pub position: Option<usize>,

    /// With `KEY:`: a top-level page beside the home page, not under it.
    #[arg(long)]
    pub root: bool,

    /// Check everything and print the plan, changing nothing.
    #[arg(long)]
    pub dry_run: bool,

    /// A title the destination already has: `fail`, or `suffix` to append
    /// " (KEY)", the source space's key.
    #[arg(long, value_parser = ["fail", "suffix"], default_value = "fail")]
    pub on_conflict: String,

    /// New titles, as a JSON object keyed by page id or current title.
    #[arg(long, value_name = "FILE", conflicts_with = "on_conflict")]
    pub title_map: Option<PathBuf>,

    /// Push the moved pages' local changes first (needs -m).
    #[arg(long)]
    pub push_first: bool,

    /// Version comment for the pages the move edits on the server.
    #[arg(long, short = 'm')]
    pub message: Option<String>,

    /// Leave links to the moved pages as they are on the server.
    #[arg(long)]
    pub no_rewrite_links: bool,

    /// Drop the space key from a rewritten link that ends up in its own
    /// space, so the next pull writes it as a file link.
    #[arg(long)]
    pub relativize: bool,

    /// How long to wait for the server to finish a move it has accepted.
    /// Data Center moves pages in the background, after it has answered.
    #[arg(long, value_name = "SECONDS", default_value_t = confed_core::crossmove::DEFAULT_WAIT_SECS)]
    pub wait: u64,
}

impl InstanceMvArgs {
    /// With `--before`/`--after` and no destination, the sibling says where
    /// to, as for `confed mv`: every argument is a page to move.
    fn sibling_is_destination(&self) -> bool {
        self.pages.len() == 1
            && self.children_of.is_none()
            && (self.before.is_some() || self.after.is_some())
    }

    /// Every argument but the last: the pages to move.
    #[must_use]
    pub fn sources(&self) -> &[String] {
        if self.sibling_is_destination() {
            return &self.pages;
        }
        &self.pages[..self.pages.len().saturating_sub(1)]
    }

    /// The last argument: where to — or, with only `--before`/`--after`, the
    /// sibling, whose place the page takes.
    pub fn destination(&self) -> &str {
        if self.sibling_is_destination() {
            return self
                .before
                .as_deref()
                .or(self.after.as_deref())
                .unwrap_or_default();
        }
        self.pages.last().map(String::as_str).unwrap_or_default()
    }
}

/// Arguments of `confed instance search`.
#[derive(Args, Debug)]
pub struct InstanceSearchArgs {
    /// CQL query, or plain text.
    pub query: Vec<String>,

    /// How many results to show at most.
    #[arg(long, default_value = "25")]
    pub limit: usize,
}

/// Arguments of `confed instance journal`.
#[derive(Args, Debug)]
pub struct InstanceJournalArgs {
    /// The journal entry [default: the only unfinished one].
    pub id: Option<String>,
}

/// Arguments of `confed instance journal list`.
#[derive(Args, Debug, Default)]
pub struct InstanceJournalListArgs {
    /// Drop this entry from the journal. The server and the workspaces are
    /// left as it left them; an unfinished one needs --yes.
    #[arg(long, value_name = "ID")]
    pub discard: Option<String>,
}

/// Arguments of `confed commands`.
#[derive(Args, Debug, Default)]
pub struct CommandsArgs {
    /// Only this command and those below it: `admin`, or `admin perms`.
    #[arg(value_name = "COMMAND")]
    pub path: Vec<String>,
}

/// Arguments of `confed completion`.
#[derive(Args, Debug)]
pub struct CompletionArgs {
    /// Shell to write the script for.
    #[arg(value_parser = ["bash", "zsh", "fish", "powershell", "elvish"])]
    pub shell: String,
}

/// A comment id as both flavors write them: digits. Anything else would go
/// into a URL path as it is, and `1/../..` names some other endpoint.
fn comment_id(text: &str) -> std::result::Result<String, String> {
    if !text.is_empty() && text.chars().all(|c| c.is_ascii_digit()) {
        Ok(text.to_string())
    } else {
        Err(format!(
            "`{text}` is not a comment id: comment ids are digits, as `comment list` shows them"
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn the_cli_definition_is_valid() {
        Cli::command().debug_assert();
    }

    #[test]
    fn global_flags_work_after_the_subcommand() {
        let cli = Cli::try_parse_from(["confed", "status", "--json", "--space", "DOCS"]).unwrap();
        assert!(cli.global.json);
        assert_eq!(cli.global.space_flag(), Some("DOCS"));
        assert_eq!(cli.command.unwrap().name(), "status");
    }

    #[test]
    fn json_mode_disables_prompting() {
        let cli = Cli::try_parse_from(["confed", "--json", "status"]).unwrap();
        assert!(!cli.global.interactive(), "--json must never prompt");
    }

    #[test]
    fn push_preview_is_an_alias_for_dry_run() {
        let cli = Cli::try_parse_from(["confed", "push", "--preview"]).unwrap();
        match cli.command.unwrap() {
            Command::Push(args) => assert!(args.dry_run),
            other => panic!("expected push, got {other:?}"),
        }
    }

    #[test]
    fn pull_takes_paths_and_scope_filters() {
        let cli =
            Cli::try_parse_from(["confed", "pull", "Handbook/**", "--label", "runbook"]).unwrap();
        match cli.command.unwrap() {
            Command::Pull(args) => {
                assert_eq!(args.paths, ["Handbook/**"]);
                assert_eq!(args.label.as_deref(), Some("runbook"));
            }
            other => panic!("expected pull, got {other:?}"),
        }
    }

    #[test]
    fn conflicting_resolve_sides_are_rejected() {
        assert!(Cli::try_parse_from(["confed", "resolve", "--ours", "--theirs", "p.md"]).is_err());
    }

    #[test]
    fn the_tui_is_a_subcommand_like_any_other() {
        let cli = Cli::try_parse_from(["confed", "tui"]).unwrap();
        assert_eq!(cli.command.unwrap().name(), "tui");
    }

    #[test]
    fn since_is_only_meaningful_with_the_changelog() {
        let cli = Cli::try_parse_from(["confed", "version", "--changelog", "--since", "0.1.0"]);
        assert!(cli.is_ok());
        assert!(Cli::try_parse_from(["confed", "version", "--since", "0.1.0"]).is_err());
    }

    #[test]
    fn instance_commands_take_several_spaces_and_an_alias() {
        let cli = Cli::try_parse_from([
            "confed", "i", "status", "--space", "DOCS,ENG", "--space", "OPS",
        ])
        .unwrap();
        assert_eq!(cli.global.space, ["DOCS", "ENG", "OPS"]);
        assert_eq!(cli.command.unwrap().name(), "instance");
        let cli = Cli::try_parse_from(["confed", "instance", "mv", "DOCS:a.md", "ENG:", "--root"])
            .unwrap();
        match cli.command.unwrap() {
            Command::Instance(InstanceCommand::Mv(args)) => {
                assert_eq!(args.destination(), "ENG:");
                assert_eq!(args.sources(), ["DOCS:a.md"]);
                assert!(args.root);
            }
            other => panic!("expected instance mv, got {other:?}"),
        }
        assert!(
            Cli::try_parse_from(["confed", "instance", "clone"]).is_err(),
            "keys or --all"
        );
    }

    #[test]
    fn a_space_for_perms_is_a_flag_or_a_target() {
        let cli = Cli::try_parse_from(["confed", "admin", "perms", "list", "--space", "DOCS"]);
        assert_eq!(cli.unwrap().global.space_flag(), Some("DOCS"));
        let cli = Cli::try_parse_from(["confed", "admin", "perms", "list", "DOCS:"]).unwrap();
        match cli.command.unwrap() {
            Command::Admin(AdminCommand::Perms(AdminPermsCommand::List { target, .. })) => {
                assert_eq!(target.as_deref(), Some("DOCS:"));
            }
            other => panic!("expected perms list, got {other:?}"),
        }
        let grant = [
            "confed",
            "admin",
            "perms",
            "grant",
            "group:writers",
            "DOCS:",
            "--op",
            "a:b",
        ];
        assert!(Cli::try_parse_from(grant).is_ok());
    }

    #[test]
    fn a_group_takes_users_or_another_groups_members() {
        let parse =
            |args: &[&str]| Cli::try_parse_from([&["confed", "admin", "group"], args].concat());
        assert!(parse(&[
            "create",
            "writers",
            "--members-from",
            "editors",
            "--dry-run"
        ])
        .is_ok());
        assert!(parse(&["add", "writers", "--members-from", "editors"]).is_ok());
        assert!(parse(&["add", "writers", "alice.ng", "--members-from", "editors"]).is_ok());
        assert!(parse(&["add", "writers"]).is_err(), "somebody to add");
        assert!(parse(&["remove", "writers"]).is_err());
    }

    #[test]
    fn perms_copy_names_two_spaces_and_optionally_one_subject() {
        let parse = |args: &[&str]| {
            Cli::try_parse_from([&["confed", "admin", "perms", "copy"], args].concat())
        };
        assert!(parse(&["--from", "DOCS", "--to", "ENG"]).is_ok());
        let renamed = [
            "--from",
            "DOCS",
            "--to",
            "ENG",
            "--subject",
            "group:a",
            "--as",
            "group:b",
        ];
        assert!(parse(&renamed).is_ok());
        assert!(parse(&["--from", "DOCS"]).is_err(), "a destination");
        assert!(
            parse(&["--from", "DOCS", "--to", "ENG", "--as", "group:b"]).is_err(),
            "--as whom?"
        );
    }

    #[test]
    fn a_new_space_can_take_another_spaces_permissions() {
        let parse = |args: &[&str]| {
            Cli::try_parse_from([&["confed", "instance", "create", "NOTES"], args].concat())
        };
        let all = [
            "--permissions-from",
            "DOCS",
            "--map",
            "group:a=group:b",
            "--create-groups",
        ];
        match parse(&all).unwrap().command.unwrap() {
            Command::Instance(InstanceCommand::Create(args)) => {
                assert_eq!(args.permissions_from.as_deref(), Some("DOCS"));
                assert_eq!(args.map, ["group:a=group:b"]);
                assert!(args.create_groups);
            }
            other => panic!("expected instance create, got {other:?}"),
        }
        assert!(
            parse(&["--map", "group:a=group:b"]).is_err(),
            "from which space?"
        );
        assert!(parse(&["--permissions-from", "DOCS", "--create-groups"]).is_err());
    }

    #[test]
    fn an_unknown_flavor_is_rejected_at_parse_time() {
        assert!(Cli::try_parse_from(["confed", "--flavor", "sharepoint", "status"]).is_err());
        assert!(Cli::try_parse_from(["confed", "--flavor", "dc", "status"]).is_ok());
    }
}
