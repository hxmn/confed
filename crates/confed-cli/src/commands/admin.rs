//! `confed admin` — users, groups and space permissions.
//!
//! Every write takes `--dry-run`, which checks what it can by reading (the
//! operations, the site's role mode, the role named) and then says what it
//! would do without doing it. Deleting a user or a group and revoking ask first
//! on a terminal, as `comment rm` does.
//!
//! No workspace is needed. At an instance root the credential is the
//! instance's, read as `confed instance` reads it; users and groups belong to
//! the whole site, and a `perms` command names its space with `KEY:` or
//! `--space`.

use crate::cli::{AdminCommand, AdminGroupCommand, AdminPermsCommand, AdminUserCommand};
use crate::context::Context;
use crate::output::{ErrorEntry, Output};
use crate::pageref::{self, UrlRef};
use confed_api::{
    AdminClient, ConfluenceClient, Group, NewUser, Principal, PrincipalKind, RoleAssignment,
    RoleMode, Secret, SpaceOperation, SpacePermission, Subject, User, UserUpdate,
};
use confed_core::config;
use confed_core::error::{ConfedError, ExitCode, Result};
use serde_json::{json, Value};
use std::fmt::Write;
use std::sync::Arc;

/// The synchronous half: read the credential before the runtime starts.
///
/// At an instance root there is no workspace to read one from, so it is the
/// instance's, found as `confed instance` finds it: the root's shared one, else
/// the first workspace's own. A base URL given by flag or environment names
/// another server, and takes the ordinary path.
pub fn prepare(ctx: &mut Context) -> Result<()> {
    let elsewhere = ctx
        .resolver
        .lookup(&config::BASE_URL, ctx.global.base_url.as_deref());
    if !ctx.has_workspace() && ctx.instance_root().is_some() && elsewhere.is_none() {
        let connection = super::instance::read_connection(ctx, &ctx.instance()?)?;
        let client = connection.client(ctx)?;
        ctx.set_client(client);
        return Ok(());
    }
    ctx.preload_credentials()
}

pub async fn run(ctx: &mut Context, command: &AdminCommand) -> Result<Output> {
    let action = command.action();
    match command {
        AdminCommand::User(c) => user(ctx, action, c).await,
        AdminCommand::Group(c) => group(ctx, action, c).await,
        AdminCommand::Perms(c) => perms(ctx, action, c).await,
    }
}

// ----------------------------------------------------------------- users ---

#[expect(
    clippy::too_many_lines,
    reason = "one arm per subcommand, each complete in itself"
)]
async fn user(ctx: &mut Context, action: &str, command: &AdminUserCommand) -> Result<Output> {
    match command {
        AdminUserCommand::Create {
            username,
            full_name,
            email,
            password_stdin,
            notify,
            dry_run,
        } => {
            let client = ctx.build_client()?;
            let password = if *notify {
                None
            } else if *password_stdin {
                Some(read_password_line()?)
            } else if ctx.is_interactive() && !*dry_run {
                Some(Secret::new(crate::prompt::read_secret(&format!(
                    "Password for {username}: "
                ))?))
            } else if *dry_run {
                None
            } else {
                return Err(ConfedError::usage_with_hint(
                    format!("no password for {username}"),
                    "pass --password-stdin and the password on stdin, or --notify to e-mail a link to set one",
                ));
            };
            let new = NewUser {
                username: username.clone(),
                full_name: full_name.clone(),
                email: email.clone(),
                password,
                notify: *notify,
            };
            if *dry_run {
                cloud_refuses_users(&client, "create a user")?;
                return Ok(planned(
                    action,
                    &[format!("create user {username} ({full_name}, {email})")],
                ));
            }
            let created = admin(&client)?.create_user(&new).await?;
            let mut human = format!("Created user {username}.\n");
            if *notify {
                let _ = writeln!(human, "{email} gets a link to set a password.");
            }
            Ok(Output::new(
                json!({ "action": action, "dry_run": false, "user": user_json(&created) }),
                human,
            ))
        }
        AdminUserCommand::Update {
            username,
            full_name,
            email,
            dry_run,
        } => {
            let client = ctx.build_client()?;
            let mut changes = Vec::new();
            if let Some(name) = full_name {
                changes.push(format!("full name to {name}"));
            }
            if let Some(address) = email {
                changes.push(format!("e-mail to {address}"));
            }
            let sentence = format!("change {username}'s {}", changes.join(" and "));
            if *dry_run {
                cloud_refuses_users(&client, "change a user's profile")?;
                return Ok(planned(action, &[sentence]));
            }
            let update = UserUpdate {
                full_name: full_name.clone(),
                email: email.clone(),
            };
            admin(&client)?.update_user(username, &update).await?;
            Ok(done(
                action,
                json!({ "username": username }),
                format!("Updated {username}.\n"),
            ))
        }
        AdminUserCommand::Disable { username, dry_run }
        | AdminUserCommand::Enable { username, dry_run } => {
            let enable = matches!(command, AdminUserCommand::Enable { .. });
            let verb = if enable { "enable" } else { "disable" };
            let client = ctx.build_client()?;
            if *dry_run {
                cloud_refuses_users(&client, "disable or enable a user")?;
                return Ok(planned(action, &[format!("{verb} user {username}")]));
            }
            admin(&client)?.set_user_enabled(username, enable).await?;
            Ok(done(
                action,
                json!({ "username": username }),
                format!("{}d {username}.\n", capitalize(verb)),
            ))
        }
        AdminUserCommand::Delete { username, dry_run } => {
            let client = ctx.build_client()?;
            if *dry_run {
                cloud_refuses_users(&client, "delete a user")?;
                return Ok(planned(action, &[format!("delete user {username}")]));
            }
            if !confirmed(ctx, &format!("Delete user {username}?"))? {
                return Ok(cancelled(action));
            }
            admin(&client)?.delete_user(username).await?;
            Ok(done(
                action,
                json!({ "username": username }),
                format!("Deleted user {username}.\n"),
            ))
        }
        AdminUserCommand::Groups { user } => {
            let client = ctx.build_client()?;
            // Somebody the server does not know is named as such (exit 6,
            // `kind` unknown_user), not a raw answer. Cloud says so with a 400.
            let groups = admin(&client)?
                .user_groups(user)
                .await
                .map_err(|e| match e {
                    confed_api::ApiError::NotFound(_) => unknown_user(user),
                    e => e.into(),
                })?;
            let mut human = String::new();
            for g in &groups {
                let _ = writeln!(human, "{}", g.name);
            }
            if groups.is_empty() {
                let _ = writeln!(human, "{user} is in no group.");
            }
            Ok(Output::new(
                json!({ "action": action, "user": user, "groups": groups.iter().map(group_json).collect::<Vec<_>>() }),
                human,
            ))
        }
    }
}

fn read_password_line() -> Result<Secret> {
    let mut line = String::new();
    std::io::stdin()
        .read_line(&mut line)
        .map_err(|e| ConfedError::io("reading the password from stdin", e))?;
    let password = line.trim_end_matches(['\r', '\n']);
    if password.is_empty() {
        return Err(ConfedError::usage(
            "--password-stdin read an empty password",
        ));
    }
    Ok(Secret::new(password))
}

// ---------------------------------------------------------------- groups ---

#[expect(
    clippy::too_many_lines,
    reason = "one arm per subcommand, each complete in itself"
)]
async fn group(ctx: &mut Context, action: &str, command: &AdminGroupCommand) -> Result<Output> {
    let client = ctx.build_client()?;
    match command {
        AdminGroupCommand::List { matching, limit } => {
            // A match is looked for in every group, then cut to the limit.
            let fetch = if matching.is_some() { None } else { *limit };
            let mut groups = admin(&client)?.list_groups(fetch).await?;
            if let Some(text) = matching {
                let wanted = text.to_lowercase();
                groups.retain(|g| g.name.to_lowercase().contains(&wanted));
                groups.truncate(limit.unwrap_or(usize::MAX));
            }
            let mut human = String::new();
            for g in &groups {
                let _ = writeln!(human, "{}", g.name);
            }
            match (groups.is_empty(), matching) {
                (true, Some(text)) => {
                    let _ = writeln!(human, "No group's name contains `{text}`.");
                }
                (true, None) => human.push_str("No groups are visible to this account.\n"),
                _ => {}
            }
            Ok(Output::new(
                json!({ "action": action, "groups": groups.iter().map(group_json).collect::<Vec<_>>() }),
                human,
            ))
        }
        AdminGroupCommand::Create {
            name,
            members_from,
            dry_run,
        } => {
            // Whose members to copy is read first: a source that is not
            // there stops the command before the group is made.
            let copied = match members_from {
                Some(source) => Some((source, read_members(&client, source, name).await?)),
                None => None,
            };
            let exists = |name: &str| {
                let rerun = match members_from {
                    Some(source) => format!(
                        "`confed admin group add {name} --members-from {source}` adds to it"
                    ),
                    None => format!("`confed admin group members {name}` lists who is in it"),
                };
                ConfedError::refused(
                    "group_exists",
                    ExitCode::Conflict,
                    format!("group {name} already exists"),
                    Some(rerun),
                )
            };
            if *dry_run {
                // A member listing answers only for a group that is there.
                match admin(&client)?.group_members(name, Some(1)).await {
                    Ok(_) => return Err(exists(name)),
                    Err(confed_api::ApiError::NotFound(_)) => {}
                    Err(e) => return Err(e.into()),
                }
                let mut steps = vec![format!("create group {name}")];
                let users = copied
                    .as_ref()
                    .map(|(_, users)| users.as_slice())
                    .unwrap_or_default();
                steps.extend(users.iter().map(|u| format!("add {u} to {name}")));
                let mut output = planned(action, &steps);
                if let Some((source, users)) = &copied {
                    output.result["members_from"] = json!(source);
                    output.result["users"] = json!(users);
                }
                return Ok(output);
            }
            let created = match admin(&client)?.create_group(name).await {
                Ok(created) => created,
                Err(confed_api::ApiError::Conflict(_)) => return Err(exists(name)),
                Err(e) => return Err(e.into()),
            };
            let mut result =
                json!({ "action": action, "dry_run": false, "group": group_json(&created) });
            let mut human = format!("Created group {name}.\n");
            let Some((source, users)) = copied else {
                return Ok(Output::new(result, human));
            };
            // A new group has nobody in it: there is no need to ask.
            let changed = change_members(&client, name, &users, true, Some(Vec::new())).await?;
            result["members_from"] = json!(source);
            changed.report(&mut result, true);
            changed.describe(&mut human, name, true);
            Ok(changed.finish(Output::new(result, human)))
        }
        AdminGroupCommand::Delete { name, dry_run } => {
            if *dry_run {
                return Ok(planned(action, &[format!("delete group {name}")]));
            }
            if !confirmed(
                ctx,
                &format!("Delete group {name}? Its members stay, but lose what it grants."),
            )? {
                return Ok(cancelled(action));
            }
            admin(&client)?.delete_group(name).await?;
            Ok(done(
                action,
                json!({ "group": { "name": name } }),
                format!("Deleted group {name}.\n"),
            ))
        }
        AdminGroupCommand::Members { name, limit } => {
            let members = admin(&client)?.group_members(name, *limit).await?;
            let mut human = String::new();
            for m in &members {
                let _ = writeln!(
                    human,
                    "{:<28} {}",
                    m.display_name,
                    m.username
                        .clone()
                        .or_else(|| m.account_id.clone())
                        .unwrap_or_default()
                );
            }
            if members.is_empty() {
                let _ = writeln!(human, "{name} has no members.");
            }
            Ok(Output::new(
                json!({ "action": action, "group": name, "members": members.iter().map(user_json).collect::<Vec<_>>() }),
                human,
            ))
        }
        AdminGroupCommand::Add {
            group,
            users,
            members_from,
            dry_run,
        } => {
            let mut users = users.clone();
            if let Some(source) = members_from {
                users.extend(read_members(&client, source, group).await?);
            }
            if *dry_run {
                let steps = users
                    .iter()
                    .map(|u| format!("add {u} to {group}"))
                    .collect::<Vec<_>>();
                let mut output = planned(action, &steps);
                if let Some(source) = members_from {
                    output.result["members_from"] = json!(source);
                    output.result["users"] = json!(users);
                }
                return Ok(output);
            }
            let mut output = update_membership(client, action, group, &users, true).await?;
            if let Some(source) = members_from {
                output.result["members_from"] = json!(source);
            }
            Ok(output)
        }
        AdminGroupCommand::Remove {
            group,
            users,
            dry_run,
        } => {
            if *dry_run {
                let steps = users
                    .iter()
                    .map(|u| format!("remove {u} from {group}"))
                    .collect::<Vec<_>>();
                return Ok(planned(action, &steps));
            }
            update_membership(client, action, group, users, false).await
        }
    }
}

/// What became of a change to who is in a group.
struct Membership {
    /// The users added or removed.
    changed: Vec<String>,
    /// Adding: already in the group. Removing: not in it. Nothing was sent
    /// for them.
    unchanged: Vec<String>,
    /// Those that failed, with why; an unknown user is one of them.
    failed: Vec<(String, ConfedError)>,
    /// Who is in the group now, read back after the change.
    members: Vec<User>,
}

/// Whether a listed member is the user the command line named: by username
/// on Data Center, by account id on Cloud.
fn is_user(member: &User, named: &str) -> bool {
    member
        .username
        .as_deref()
        .is_some_and(|u| u.eq_ignore_ascii_case(named))
        || member.account_id.as_deref() == Some(named)
        || member.user_key.as_deref() == Some(named)
}

/// How a member is named on the command line.
fn user_arg(member: &User) -> Option<String> {
    member
        .username
        .clone()
        .or_else(|| member.account_id.clone())
}

/// Ask the server whether it knows `user`, named as the command line names
/// one: a username on Data Center, an account id on Cloud.
async fn check_user(client: &Arc<dyn ConfluenceClient>, user: &str) -> confed_api::ApiResult<()> {
    let reference = match client.flavor() {
        confed_api::Flavor::Cloud => confed_api::UserReference::AccountId(user.to_string()),
        confed_api::Flavor::DataCenter => confed_api::UserReference::Username(user.to_string()),
    };
    client.lookup_user(&reference).await.map(drop)
}

fn unknown_user(user: &str) -> ConfedError {
    ConfedError::refused(
        "unknown_user",
        ExitCode::NotFound,
        format!("no user {user}"),
        Some(
            "a user is a username on Data Center and an account id on Cloud; `confed user \
             search NAME` prints both"
                .into(),
        ),
    )
}

/// Everybody in `source`, named as `group add` takes them, to be added to
/// `target`.
async fn read_members(
    client: &Arc<dyn ConfluenceClient>,
    source: &str,
    target: &str,
) -> Result<Vec<String>> {
    if source == target {
        return Err(ConfedError::usage(format!(
            "--members-from {source} names the group itself: its members are in it already"
        )));
    }
    let members = admin(client)?.group_members(source, None).await?;
    Ok(members.iter().filter_map(user_arg).collect())
}

/// Add `users` to `group`, or remove them, one at a time, carrying on past a
/// failure. `before` is who is in the group, when the caller knows; reading it
/// here also says that a group does not exist before anything is sent.
async fn change_members(
    client: &Arc<dyn ConfluenceClient>,
    group: &str,
    users: &[String],
    add: bool,
    before: Option<Vec<User>>,
) -> Result<Membership> {
    let api = admin(client)?;
    let before = match before {
        Some(members) => members,
        None => api.group_members(group, None).await?,
    };
    let mut done = Membership {
        changed: Vec::new(),
        unchanged: Vec::new(),
        failed: Vec::new(),
        members: Vec::new(),
    };
    let mut seen: Vec<&str> = Vec::new();
    for user in users {
        if seen.iter().any(|s| s.eq_ignore_ascii_case(user)) {
            continue;
        }
        seen.push(user);
        let member = before.iter().any(|m| is_user(m, user));
        let outcome = match (add, member) {
            (true, true) | (false, false) => {
                // Nothing to send. Somebody who is not in the group may be
                // nobody at all, which only the server can say.
                let known = if member {
                    Ok(())
                } else {
                    check_user(client, user).await
                };
                match known {
                    Ok(()) => {
                        done.unchanged.push(user.clone());
                        continue;
                    }
                    Err(e) => Err(e),
                }
            }
            (true, false) => api.add_group_member(group, user).await,
            (false, true) => api.remove_group_member(group, user).await,
        };
        match outcome {
            Ok(()) => done.changed.push(user.clone()),
            // The group is there: what was not found is the user.
            Err(confed_api::ApiError::NotFound(_)) => {
                done.failed.push((user.clone(), unknown_user(user)));
            }
            Err(e) => done.failed.push((user.clone(), e.into())),
        }
    }
    // Cloud's membership listing trails a change by a second or few: read
    // it back until it shows the change, for a few seconds at most.
    let shows = |members: &[User]| {
        done.changed
            .iter()
            .all(|user| members.iter().any(|m| is_user(m, user)) == add)
    };
    let mut members = api.group_members(group, None).await?;
    for _ in 0..MEMBERSHIP_READ_BACKS {
        if shows(&members) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        members = api.group_members(group, None).await?;
    }
    done.members = members;
    Ok(done)
}

/// How many more times a membership change is read back before the listing
/// is reported as it is.
const MEMBERSHIP_READ_BACKS: usize = 5;

impl Membership {
    /// The users that failed because the server knows nobody by that name.
    fn unknown(&self) -> Vec<&str> {
        self.failed
            .iter()
            .filter(|(_, e)| e.kind() == Some("unknown_user"))
            .map(|(user, _)| user.as_str())
            .collect()
    }

    /// The fields every membership change reports, beside its own.
    fn report(&self, result: &mut Value, add: bool) {
        result["users"] = json!(self.changed);
        result[if add {
            "already_members"
        } else {
            "not_members"
        }] = json!(self.unchanged);
        result["unknown_users"] = json!(self.unknown());
        result["members"] = self.members.iter().map(user_json).collect();
    }

    fn describe(&self, human: &mut String, group: &str, add: bool) {
        for user in &self.changed {
            let _ = writeln!(human, "{} {user}", if add { "added  " } else { "removed" });
        }
        for user in &self.unchanged {
            let why = if add {
                "already a member"
            } else {
                "not a member"
            };
            let _ = writeln!(human, "kept    {user} ({why})");
        }
        for (user, e) in &self.failed {
            let _ = writeln!(human, "failed  {user}: {e}");
        }
        let names: Vec<String> = self.members.iter().filter_map(user_arg).collect();
        let _ = match names.len() {
            0 => writeln!(human, "{group} has no members."),
            n => writeln!(
                human,
                "{group} has {}: {}",
                crate::output::plural(n, "member", "members"),
                names.join(", ")
            ),
        };
    }

    /// The exit code and the errors of a change some of which failed: a
    /// partial success when anybody went through, else the first failure's.
    fn finish(self, mut output: Output) -> Output {
        let Some(first) = self.failed.first().map(|(_, e)| e.exit_code()) else {
            return output;
        };
        let nobody = self.changed.is_empty() && self.unchanged.is_empty();
        output.exit = if nobody { first } else { ExitCode::Partial };
        output.with_errors(
            self.failed
                .iter()
                .map(|(_, e)| ErrorEntry::from_error(e))
                .collect(),
        )
    }
}

/// `group add` and `group remove`.
async fn update_membership(
    client: Arc<dyn ConfluenceClient>,
    action: &str,
    group: &str,
    users: &[String],
    add: bool,
) -> Result<Output> {
    let mut done = change_members(&client, group, users, add, None).await?;
    // One user, and it failed: that is the command's own failure.
    if users.len() == 1 && !done.failed.is_empty() {
        return Err(done.failed.remove(0).1);
    }
    let mut result = json!({ "action": action, "dry_run": false, "group": group });
    done.report(&mut result, add);
    let mut human = String::new();
    done.describe(&mut human, group, add);
    Ok(done.finish(Output::new(result, human)))
}

// ----------------------------------------------------------- permissions ---

struct PermsScope<'a> {
    action: &'a str,
    client: &'a Arc<dyn ConfluenceClient>,
    mode: RoleMode,
    space: &'a str,
}

async fn perms(ctx: &mut Context, action: &str, command: &AdminPermsCommand) -> Result<Output> {
    let (subject, target) = match command {
        AdminPermsCommand::Copy {
            from,
            to,
            only,
            grantee,
            dry_run,
        } => {
            let only = only.as_deref().map(parse_subject).transpose()?;
            let grantee = grantee.as_deref().map(parse_subject).transpose()?;
            let (from, to) = (space_target(from)?, space_target(to)?);
            return copy(ctx, action, &from, &to, only, grantee, *dry_run).await;
        }
        AdminPermsCommand::List { target, .. } | AdminPermsCommand::Roles { target } => {
            ("", target.as_deref())
        }
        AdminPermsCommand::Grant {
            subject, target, ..
        }
        | AdminPermsCommand::Revoke {
            subject, target, ..
        } => subject_and_space(subject, target.as_deref()),
    };
    let space = resolve_space(ctx, target)?;
    let client = ctx.build_client()?;
    let mode = admin(&client)?.space_role_mode().await?;
    let scope = PermsScope {
        action,
        client: &client,
        mode,
        space: &space,
    };
    match command {
        AdminPermsCommand::List { only, compact, .. } => {
            list_perms(&scope, only.as_deref(), *compact).await
        }
        AdminPermsCommand::Roles { .. } => list_roles(&scope).await,
        AdminPermsCommand::Grant {
            role: Some(role),
            dry_run,
            ..
        } => grant_role(&scope, subject, role, *dry_run).await,
        AdminPermsCommand::Grant { ops, dry_run, .. } => {
            grant_operations(&scope, subject, ops, *dry_run).await
        }
        AdminPermsCommand::Revoke {
            role: true,
            dry_run,
            ..
        } => revoke_role(ctx, &scope, subject, *dry_run).await,
        AdminPermsCommand::Revoke { ops, dry_run, .. } => {
            revoke_operations(ctx, &scope, subject, ops, *dry_run).await
        }
        AdminPermsCommand::Copy { .. } => {
            unreachable!("copy names its two spaces itself and returned above")
        }
    }
}

async fn list_perms(scope: &PermsScope<'_>, only: Option<&str>, compact: bool) -> Result<Output> {
    let PermsScope {
        action,
        client,
        mode,
        space,
    } = *scope;
    let only = only.map(parse_subject).transpose()?;
    let (mut permissions, mut assignments) = read_grants(admin(client)?, mode, space).await?;
    let roles = if mode.assigns_roles() {
        admin(client)?.space_roles(space).await?
    } else {
        Vec::new()
    };
    if let Some(subject) = &only {
        permissions.retain(|p| is_subject(&p.principal, subject));
        assignments.retain(|a| is_subject(&a.principal, subject));
    }
    let role_name = |id: &str| roles.iter().find(|r| r.id == id).map(|r| r.name.clone());
    let held = holdings(&permissions, &assignments);

    let mut human = String::new();
    for h in &held {
        let mut what = list_operations(&h.operations).replace(", ", " ");
        if let Some(id) = &h.role {
            let role = role_name(id).unwrap_or_else(|| id.clone());
            let _ = write!(
                what,
                "{}role {role}",
                if what.is_empty() { "" } else { "  " }
            );
        }
        let _ = writeln!(human, "{:<32} {what}", subject_label(&h.principal));
    }
    match (held.is_empty(), &only) {
        (true, Some(subject)) => {
            let _ = writeln!(human, "Nothing is granted to {subject} in {space}.");
        }
        (true, None) => {
            let _ = writeln!(human, "Nothing is granted in {space}.");
        }
        _ => {}
    }

    let mut result = json!({ "action": action, "space": space, "mode": mode.as_str() });
    if let Some(subject) = &only {
        result["subject"] = json!(subject_arg_of(subject));
    }
    if compact {
        result["subjects"] = held
            .iter()
            .map(|h| holding_json(h, h.role.as_deref().and_then(role_name).as_deref()))
            .collect();
    } else {
        result["permissions"] = permissions
            .iter()
            .map(|p| {
                json!({
                    "subject": principal_json(&p.principal),
                    "operation": p.operation.to_string(),
                    "id": p.id,
                })
            })
            .collect();
        result["assignments"] = assignments
            .iter()
            .map(|a| {
                json!({
                    "subject": principal_json(&a.principal),
                    "role_id": a.role_id,
                    "role": role_name(&a.role_id),
                })
            })
            .collect();
    }
    Ok(Output::new(result, human))
}

async fn list_roles(scope: &PermsScope<'_>) -> Result<Output> {
    let PermsScope {
        action,
        client,
        mode,
        space,
    } = *scope;
    require_roles(mode, "list space roles")?;
    let roles = admin(client)?.space_roles(space).await?;
    let mut human = String::new();
    for r in &roles {
        let _ = writeln!(
            human,
            "{:<20} {}",
            r.name,
            r.description.clone().unwrap_or_default()
        );
    }
    Ok(Output::new(
        json!({
            "action": action,
            "space": space,
            "roles": roles.iter().map(|r| json!({
                "id": r.id, "name": r.name, "type": r.kind, "description": r.description,
            })).collect::<Vec<_>>(),
        }),
        human,
    ))
}

async fn grant_role(
    scope: &PermsScope<'_>,
    subject: &str,
    role: &str,
    dry_run: bool,
) -> Result<Output> {
    let PermsScope {
        action,
        client,
        mode,
        space,
    } = *scope;
    let who = parse_subject(subject)?;
    require_roles(mode, "assign a space role")?;
    let roles = admin(client)?.space_roles(space).await?;
    let found = roles
        .iter()
        .find(|r| r.id == role || r.name.eq_ignore_ascii_case(role))
        .ok_or_else(|| {
            // A role the space does not have is not found (6), as
            // an unknown group or user is.
            ConfedError::refused(
                "unknown_role",
                ExitCode::NotFound,
                format!("{space} has no role {role}"),
                Some(format!(
                    "the roles are: {}",
                    roles
                        .iter()
                        .map(|r| r.name.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                )),
            )
        })?;
    let sentence = format!("give {who} the {} role in {space}", found.name);
    if dry_run {
        // What the real run is refused, the dry run is too.
        if matches!(who, Subject::Anonymous) && client.flavor() == confed_api::Flavor::Cloud {
            return Err(confed_api::ApiError::unsupported(
                client.flavor(),
                confed_cloud::ANONYMOUS_ROLE,
            )
            .into());
        }
        return Ok(planned(action, &[sentence]));
    }
    admin(client)?
        .set_space_role(space, &who, Some(&found.id))
        .await
        .map_err(|e| match e {
            confed_api::ApiError::NotFound(_) => no_such_subject(&who, e),
            e => e.into(),
        })?;
    Ok(done(
        action,
        json!({ "space": space, "subject": subject, "role": found.name, "role_id": found.id }),
        format!("Gave {who} the {} role in {space}.\n", found.name),
    ))
}

async fn grant_operations(
    scope: &PermsScope<'_>,
    subject: &str,
    ops: &[String],
    dry_run: bool,
) -> Result<Output> {
    let PermsScope {
        action,
        client,
        mode,
        space,
    } = *scope;
    let who = parse_subject(subject)?;
    let operations = parse_operations(client.as_ref(), ops)?;
    require_permissions(mode, "grant space permissions")?;
    let listed = list_operations(&operations);
    if dry_run {
        return Ok(planned(
            action,
            &[format!("grant {who} {listed} in {space}")],
        ));
    }
    // A subject the server cannot find is named, with its kind, as
    // `perms copy --as` names it.
    admin(client)?
        .grant_space_permissions(space, &who, &operations)
        .await
        .map_err(|e| match e {
            confed_api::ApiError::NotFound(_) => no_such_subject(&who, e),
            e => e.into(),
        })?;
    let held = read_held(client, space, &who).await?;
    Ok(done(
        action,
        json!({
            "space": space,
            "subject": subject,
            "operations": operations_json(&operations),
            "held": operations_json(&held),
        }),
        format!(
            "Granted {who} {listed} in {space}.\n{}",
            holds_line(&who, space, &held)
        ),
    ))
}

async fn revoke_role(
    ctx: &Context,
    scope: &PermsScope<'_>,
    subject: &str,
    dry_run: bool,
) -> Result<Output> {
    let PermsScope {
        action,
        client,
        mode,
        space,
    } = *scope;
    let who = parse_subject(subject)?;
    require_roles(mode, "take a space role away")?;
    // A subject with no role has none to take away: said, and
    // nothing is sent.
    let holds = admin(client)?
        .space_role_assignments(space)
        .await?
        .iter()
        .any(|a| is_subject(&a.principal, &who) && !a.role_id.is_empty());
    if !holds {
        return Ok(done(
            action,
            json!({ "space": space, "subject": subject, "role": Value::Null, "revoked": false }),
            format!("{who} has no role in {space}; nothing to take away.\n"),
        ));
    }
    if dry_run {
        return Ok(planned(
            action,
            &[format!("take {who}'s role in {space} away")],
        ));
    }
    if !confirmed(ctx, &format!("Take {who}'s role in {space} away?"))? {
        return Ok(cancelled(action));
    }
    admin(client)?.set_space_role(space, &who, None).await?;
    Ok(done(
        action,
        json!({ "space": space, "subject": subject, "role": Value::Null }),
        format!("Took {who}'s role in {space} away.\n"),
    ))
}

async fn revoke_operations(
    ctx: &Context,
    scope: &PermsScope<'_>,
    subject: &str,
    ops: &[String],
    dry_run: bool,
) -> Result<Output> {
    let PermsScope {
        action,
        client,
        mode,
        space,
    } = *scope;
    let who = parse_subject(subject)?;
    let operations = parse_operations(client.as_ref(), ops)?;
    require_permissions(mode, "revoke space permissions")?;
    let listed = list_operations(&operations);
    if dry_run {
        return Ok(planned(
            action,
            &[format!("revoke {listed} from {who} in {space}")],
        ));
    }
    if !confirmed(ctx, &format!("Revoke {listed} from {who} in {space}?"))? {
        return Ok(cancelled(action));
    }
    admin(client)?
        .revoke_space_permissions(space, &who, &operations)
        .await?;
    let held = read_held(client, space, &who).await?;
    Ok(done(
        action,
        json!({
            "space": space,
            "subject": subject,
            "operations": operations_json(&operations),
            "held": operations_json(&held),
        }),
        format!(
            "Revoked {listed} from {who} in {space}.\n{}",
            holds_line(&who, space, &held)
        ),
    ))
}

/// `perms copy`.
async fn copy(
    ctx: &mut Context,
    action: &str,
    from: &str,
    to: &str,
    only: Option<Subject>,
    grantee: Option<Subject>,
    dry_run: bool,
) -> Result<Output> {
    if from.eq_ignore_ascii_case(to) && grantee.is_none() {
        return Err(ConfedError::usage_with_hint(
            format!("--from and --to both name {from}: every subject holds there what it holds"),
            "name another space, or one subject with --subject and another with --as",
        ));
    }
    let client = ctx.build_client()?;
    // Whoever --as names has to be there before anything is granted.
    if let Some(subject) = &grantee {
        check_subject(&client, subject).await?;
    }
    let renames: Vec<(Subject, Subject)> = only.clone().zip(grantee.clone()).into_iter().collect();
    let request = CopyRequest {
        from,
        to,
        only: only.as_ref(),
        renames: &renames,
        dry_run,
        read_destination: true,
    };
    let mut copied = copy_permissions(&client, &request).await?;
    // One subject, and it failed: that is the command's own failure.
    if only.is_some() && !copied.failed.is_empty() {
        return Err(copied.failed.remove(0));
    }

    let mut result = json!({ "action": action, "dry_run": dry_run });
    if let Some(subject) = &only {
        result["subject"] = json!(subject_arg_of(subject));
    }
    if let Some(subject) = &grantee {
        result["as"] = json!(subject_arg_of(subject));
    }
    copied.report(&mut result);
    let mut human = std::mem::take(&mut copied.human);
    if dry_run {
        result["planned"] = json!(copied.planned);
        human.push_str("Nothing was sent (--dry-run).\n");
    }
    Ok(copied.finish(Output::new(result, human)))
}

/// What to copy, from where to where.
pub(crate) struct CopyRequest<'a> {
    pub from: &'a str,
    pub to: &'a str,
    /// One subject's, or with `None` every subject's.
    pub only: Option<&'a Subject>,
    /// Subjects whose permissions go to another subject: who holds them in
    /// the source, and who gets them.
    pub renames: &'a [(Subject, Subject)],
    pub dry_run: bool,
    /// False when the destination is not there yet (a space about to be
    /// created): then nothing is read from it, and nothing is "already there".
    pub read_destination: bool,
}

/// What a copy of permissions did, or under `--dry-run` would do.
pub(crate) struct PermsCopy {
    from: String,
    to: String,
    mode: RoleMode,
    /// One entry per subject copied.
    copied: Vec<Value>,
    /// Subjects no command can grant to, each with why.
    skipped: Vec<Value>,
    /// One sentence per change, for a dry run.
    pub planned: Vec<String>,
    pub human: String,
    /// The subjects that could not be granted to.
    pub failed: Vec<ConfedError>,
}

impl PermsCopy {
    /// The fields a copy reports, beside the command's own.
    pub(crate) fn report(&self, result: &mut Value) {
        result["from"] = json!(self.from);
        result["to"] = json!(self.to);
        result["mode"] = json!(self.mode.as_str());
        result["copied"] = json!(self.copied);
        result["skipped"] = json!(self.skipped);
    }

    /// The exit code and the errors of a copy some of which failed: a partial
    /// success when any subject went through, else the first failure's code.
    pub(crate) fn finish(self, mut output: Output) -> Output {
        let Some(first) = self.failed.first().map(ConfedError::exit_code) else {
            return output;
        };
        let none = self.copied.iter().all(|entry| entry["ok"] == json!(false));
        output.exit = if none { first } else { ExitCode::Partial };
        output.with_errors(self.failed.iter().map(ErrorEntry::from_error).collect())
    }
}

/// What `instance create --permissions-from` asks for, checked while there is
/// still nothing to undo: the source is readable, every `--map` names a
/// subject that holds something there, and whoever it maps to exists or is a
/// group that will be made.
pub(crate) struct PermissionPlan {
    from: String,
    renames: Vec<(Subject, Subject)>,
    groups: Vec<NewGroup>,
    /// What the copy would grant in a space that grants nothing yet.
    preview: PermsCopy,
}

struct NewGroup {
    name: String,
    members_from: Option<String>,
    users: Vec<String>,
}

impl PermissionPlan {
    /// One sentence per change, for a dry run.
    pub(crate) fn steps(&self) -> Vec<String> {
        let groups = self.groups.iter().map(|group| match &group.members_from {
            Some(source) => format!(
                "create group {} with the {} of {source}",
                group.name,
                crate::output::plural(group.users.len(), "member", "members")
            ),
            None => format!("create group {}", group.name),
        });
        groups.chain(self.preview.planned.iter().cloned()).collect()
    }

    /// What a dry run reports as `permissions`.
    pub(crate) fn preview(&self) -> Value {
        let mut result = json!({});
        self.preview.report(&mut result);
        result["groups_created"] = self
            .groups
            .iter()
            .map(|group| {
                json!({
                    "group": group.name,
                    "members_from": group.members_from,
                    "users": group.users,
                })
            })
            .collect();
        result
    }

    pub(crate) fn from(&self) -> &str {
        &self.from
    }
}

/// `group:OLD=group:NEW`.
fn parse_map(text: &str) -> Result<(Subject, Subject)> {
    let (old, new) = text.split_once('=').ok_or_else(|| {
        ConfedError::usage_with_hint(
            format!("--map `{text}` names nobody to grant to"),
            "write it OLD=NEW, each a subject: --map group:tech-writers=group:notes-team",
        )
    })?;
    Ok((parse_subject(old.trim())?, parse_subject(new.trim())?))
}

/// Check a copy of `from`'s permissions into `to`, a space that does not
/// exist yet, and say what it would do.
pub(crate) async fn plan_permissions(
    client: &Arc<dyn ConfluenceClient>,
    from: &str,
    to: &str,
    maps: &[String],
    create_groups: bool,
) -> Result<PermissionPlan> {
    let from = space_target(from)?;
    let renames = maps
        .iter()
        .map(|m| parse_map(m))
        .collect::<Result<Vec<_>>>()?;
    let request = CopyRequest {
        from: &from,
        to,
        only: None,
        renames: &renames,
        dry_run: true,
        read_destination: false,
    };
    let preview = copy_permissions(client, &request).await?;
    let mut groups = Vec::new();
    for (old, new) in &renames {
        let old_arg = subject_arg_of(old);
        let holds = |entry: &Value| {
            entry["from"]
                .as_str()
                .is_some_and(|held| held.eq_ignore_ascii_case(&old_arg))
        };
        if !preview.copied.iter().any(holds) {
            return Err(ConfedError::refused(
                "nothing_to_copy",
                ExitCode::NotFound,
                format!("{old} holds nothing in {from}, so --map {old_arg}=… would grant nothing"),
                Some(format!(
                    "`confed admin perms list {from}: --compact` lists who does"
                )),
            ));
        }
        match (check_subject(client, new).await, new, old) {
            (Ok(()), _, _) => {}
            (Err(e), Subject::Group(name), _) if e.kind() == Some("unknown_group") => {
                if !create_groups {
                    return Err(ConfedError::refused(
                        "unknown_group",
                        ExitCode::NotFound,
                        format!("no group {name}"),
                        Some(format!(
                            "--create-groups makes it, with the members of {old}; or create it \
                             first with `confed admin group create {name}`"
                        )),
                    ));
                }
                let (source, users) = match old {
                    Subject::Group(source) => (
                        Some(source.clone()),
                        read_members(client, source, name).await?,
                    ),
                    _ => (None, Vec::new()),
                };
                if !groups.iter().any(|made: &NewGroup| &made.name == name) {
                    groups.push(NewGroup {
                        name: name.clone(),
                        members_from: source,
                        users,
                    });
                }
            }
            (Err(e), _, _) => return Err(e),
        }
    }
    Ok(PermissionPlan {
        from,
        renames,
        groups,
        preview,
    })
}

/// What [`apply_permissions`] did.
pub(crate) struct PermissionsApplied {
    /// `permissions` in the result: the copy, and the groups made for it.
    pub result: Value,
    pub human: String,
    /// What failed, one error each; the rest went through.
    pub failed: Vec<ConfedError>,
}

/// Make the groups a plan needs, then copy the permissions into `to`.
pub(crate) async fn apply_permissions(
    client: &Arc<dyn ConfluenceClient>,
    plan: &PermissionPlan,
    to: &str,
) -> Result<PermissionsApplied> {
    let mut human = String::new();
    let mut failed = Vec::new();
    let mut made = Vec::new();
    for group in &plan.groups {
        let name = &group.name;
        if let Err(e) = admin(client)?.create_group(name).await {
            failed.push(e.into());
            continue;
        }
        let changed = change_members(client, name, &group.users, true, Some(Vec::new())).await?;
        let mut entry = json!({ "group": name, "members_from": group.members_from });
        changed.report(&mut entry, true);
        let _ = writeln!(human, "Created group {name}.");
        changed.describe(&mut human, name, true);
        failed.extend(changed.failed.into_iter().map(|(_, e)| e));
        made.push(entry);
    }
    let request = CopyRequest {
        from: &plan.from,
        to,
        only: None,
        renames: &plan.renames,
        dry_run: false,
        read_destination: true,
    };
    let mut copied = copy_permissions(client, &request).await?;
    let mut result = json!({});
    copied.report(&mut result);
    result["groups_created"] = json!(made);
    human.push_str(&copied.human);
    failed.append(&mut copied.failed);
    Ok(PermissionsApplied {
        result,
        human,
        failed,
    })
}

type Grants = (Vec<SpacePermission>, Vec<RoleAssignment>);

/// Everything a space grants: its permissions, and on a site that assigns
/// them its roles. Each is asked for only where the site's mode has it.
async fn read_grants(api: &dyn AdminClient, mode: RoleMode, space: &str) -> Result<Grants> {
    let permissions = if mode.grants_permissions() {
        api.space_permissions(space).await?
    } else {
        Vec::new()
    };
    let assignments = if mode.assigns_roles() {
        api.space_role_assignments(space).await?
    } else {
        Vec::new()
    };
    Ok((permissions, assignments))
}

/// One subject of the copy.
struct CopyItem {
    from: String,
    to: Subject,
    already: Vec<SpaceOperation>,
    missing: Vec<SpaceOperation>,
    /// The role held in the source, and whether the destination lacks it.
    role: Option<(String, bool)>,
    error: Option<ConfedError>,
}

/// Grant in `request.to` what subjects hold in `request.from`, leaving alone
/// what is there already, and read the destination back.
pub(crate) async fn copy_permissions(
    client: &Arc<dyn ConfluenceClient>,
    request: &CopyRequest<'_>,
) -> Result<PermsCopy> {
    let api = admin(client)?;
    let (from, to) = (request.from, request.to);
    let mode = api.space_role_mode().await?;
    let (permissions, assignments) = read_grants(api, mode, from).await?;
    let mut source = holdings(&permissions, &assignments);
    if let Some(only) = request.only {
        source.retain(|h| is_subject(&h.principal, only));
        if source.is_empty() {
            return Err(ConfedError::refused(
                "nothing_to_copy",
                ExitCode::NotFound,
                format!("{only} holds nothing in {from}"),
                Some(format!(
                    "`confed admin perms list {from}: --compact` lists who does"
                )),
            ));
        }
    }
    let before = if request.read_destination {
        read_grants(api, mode, to).await?
    } else {
        (Vec::new(), Vec::new())
    };

    let (mut items, skipped) = plan_items(&source, &before, request.renames, client.flavor());

    // A role is said by its name, as the browser shows it; its id is what
    // the request carries.
    let roles = if items.iter().any(|i| i.role.is_some()) {
        api.space_roles(from).await.unwrap_or_default()
    } else {
        Vec::new()
    };
    let role_name = |id: &str| {
        roles
            .iter()
            .find(|r| r.id == id)
            .map_or_else(|| id.to_string(), |r| r.name.clone())
    };
    let mut planned = Vec::new();
    for item in &mut items {
        if !item.missing.is_empty() {
            planned.push(format!(
                "grant {} {} in {to}",
                item.to,
                list_operations(&item.missing)
            ));
            if !request.dry_run {
                if let Err(e) = api
                    .grant_space_permissions(to, &item.to, &item.missing)
                    .await
                {
                    item.error = Some(no_such_subject(&item.to, e));
                    continue;
                }
            }
        }
        if let Some((role, true)) = &item.role {
            planned.push(format!(
                "give {} the role {} in {to}",
                item.to,
                role_name(role)
            ));
            if !request.dry_run {
                if let Err(e) = api.set_space_role(to, &item.to, Some(role)).await {
                    item.error = Some(no_such_subject(&item.to, e));
                }
            }
        }
    }
    // What it came to, read back: a dry run changed nothing to read.
    let after = if request.dry_run {
        None
    } else {
        Some(read_grants(api, mode, to).await?)
    };

    let report = describe_copy(
        request,
        items,
        &skipped,
        after
            .as_ref()
            .map(|(permissions, _)| permissions.as_slice()),
    );
    Ok(PermsCopy {
        from: from.to_string(),
        to: to.to_string(),
        mode,
        copied: report.copied,
        skipped,
        planned,
        human: report.human,
        failed: report.failed,
    })
}

fn plan_items(
    source: &[Holding],
    before: &Grants,
    renames: &[(Subject, Subject)],
    flavor: confed_api::Flavor,
) -> (Vec<CopyItem>, Vec<Value>) {
    let mut items = Vec::new();
    let mut skipped = Vec::new();
    for holding in source {
        let Some(subject) = subject_of(&holding.principal, flavor) else {
            let reason = match holding.principal.kind {
                PrincipalKind::User => "the server no longer knows this user",
                PrincipalKind::Group => "the server gives this group no name",
                _ => "nothing can be granted to this kind of subject through the API",
            };
            skipped.push(json!({ "subject": subject_arg(&holding.principal), "reason": reason }));
            continue;
        };
        let mapping = renames
            .iter()
            .find(|(old, _)| is_subject(&holding.principal, old));
        let to_subject = mapping.map_or(subject, |(_, new)| new.clone());
        let held = operations_of(&before.0, &to_subject);
        let (already, missing) = holding
            .operations
            .iter()
            .cloned()
            .partition(|op| held.contains(op));
        let role = holding.role.clone().map(|id| {
            let there = before
                .1
                .iter()
                .any(|a| is_subject(&a.principal, &to_subject) && a.role_id == id);
            (id, !there)
        });
        items.push(CopyItem {
            from: subject_arg(&holding.principal),
            to: to_subject,
            already,
            missing,
            role,
            error: None,
        });
    }
    (items, skipped)
}

struct CopyReport {
    copied: Vec<Value>,
    human: String,
    failed: Vec<ConfedError>,
}

fn describe_copy(
    request: &CopyRequest<'_>,
    items: Vec<CopyItem>,
    skipped: &[Value],
    after: Option<&[SpacePermission]>,
) -> CopyReport {
    let (from, to) = (request.from, request.to);
    let mut human = String::new();
    let mut copied = Vec::new();
    let mut failed = Vec::new();
    let _ = writeln!(human, "{from} → {to}");
    for item in items {
        let to_arg = subject_arg_of(&item.to);
        let ok = item.error.is_none();
        let granted = if ok { item.missing.clone() } else { Vec::new() };
        let mut entry = json!({
            "from": item.from,
            "subject": to_arg,
            "ok": ok,
            "granted": operations_json(&granted),
            "already_granted": operations_json(&item.already),
        });
        let _ = if item.from == to_arg {
            writeln!(human, "{to_arg}")
        } else {
            writeln!(human, "{} → {to_arg}", item.from)
        };
        let verb = if request.dry_run {
            "would grant"
        } else {
            "granted"
        };
        if !granted.is_empty() {
            let _ = writeln!(human, "  {verb}: {}", list_operations(&granted));
        }
        if !item.already.is_empty() {
            let _ = writeln!(human, "  already there: {}", list_operations(&item.already));
        }
        if let Some((role, missing)) = &item.role {
            entry["role_id"] = json!(role);
            entry["role_assigned"] = json!(*missing && ok);
            let what = match (*missing, request.dry_run) {
                (false, _) => "already there",
                (true, true) => "would assign",
                (true, false) => "assigned",
            };
            let _ = writeln!(human, "  role {role}: {what}");
        }
        if let Some(permissions) = after {
            let held = operations_of(permissions, &item.to);
            entry["held"] = json!(operations_json(&held));
            let _ = writeln!(human, "  now holds: {}", list_operations(&held));
        }
        if let Some(e) = item.error {
            let _ = writeln!(human, "  failed: {e}");
            failed.push(e);
        }
        copied.push(entry);
    }
    if copied.is_empty() {
        let _ = writeln!(human, "{from} grants nothing that can be copied.");
    }
    for entry in skipped {
        let text = |key: &str| entry[key].as_str().unwrap_or_default().to_string();
        let _ = writeln!(human, "skipped {} ({})", text("subject"), text("reason"));
    }
    CopyReport {
        copied,
        human,
        failed,
    }
}

/// How a listed principal is named to a client: a group by name, a user by
/// username on Data Center and by account id on Cloud. `None` for one no
/// permission can be granted to.
fn subject_of(principal: &Principal, flavor: confed_api::Flavor) -> Option<Subject> {
    match (principal.kind, flavor) {
        (PrincipalKind::Anonymous, _) => Some(Subject::Anonymous),
        (PrincipalKind::Group, _) => principal
            .name
            .clone()
            .or_else(|| principal.id.clone())
            .map(Subject::Group),
        (PrincipalKind::User, confed_api::Flavor::DataCenter) => {
            principal.username.clone().map(Subject::User)
        }
        (PrincipalKind::User, confed_api::Flavor::Cloud) => principal.id.clone().map(Subject::User),
        (PrincipalKind::Other, _) => None,
    }
}

/// A grant the server answered "not found" to, in a space that is there: it
/// is the subject that is missing.
fn no_such_subject(subject: &Subject, error: confed_api::ApiError) -> ConfedError {
    match (subject, &error) {
        (Subject::User(user), confed_api::ApiError::NotFound(_)) => unknown_user(user),
        (Subject::Group(group), confed_api::ApiError::NotFound(_)) => unknown_group(group),
        _ => error.into(),
    }
}

fn unknown_group(group: &str) -> ConfedError {
    ConfedError::refused(
        "unknown_group",
        ExitCode::NotFound,
        format!("no group {group}"),
        Some(format!(
            "`confed admin group create {group}` makes it (`--members-from GROUP` with another's \
             members); `confed admin group list --match TEXT` finds one by part of its name"
        )),
    )
}

/// Refuse a subject the server does not know, before anything is granted to it.
async fn check_subject(client: &Arc<dyn ConfluenceClient>, subject: &Subject) -> Result<()> {
    let found = match subject {
        Subject::Anonymous => return Ok(()),
        Subject::Group(group) => admin(client)?.group_members(group, Some(1)).await.map(drop),
        Subject::User(user) => check_user(client, user).await,
    };
    found.map_err(|e| no_such_subject(subject, e))
}

/// The space a `perms` command is about: its `KEY:` target, else `--space`
/// (or `CONFED_SPACE`), else the workspace's. Nothing is guessed: at an
/// instance root, with every space to choose from, one must be named.
fn resolve_space(ctx: &Context, target: Option<&str>) -> Result<String> {
    if let Some(target) = target {
        return space_target(target);
    }
    if let Some(found) = ctx.resolver.lookup(&config::SPACE, ctx.global.space_flag()) {
        return Ok(found.value);
    }
    if ctx.is_interactive() {
        return Ok(ctx.space_key()?.value);
    }
    let registered: Vec<String> = ctx
        .instance()
        .and_then(|i| i.enabled_members())
        .map(|members| members.into_iter().map(|m| m.space_key).collect())
        .unwrap_or_default();
    let mut hint = "name the space: `KEY:` after the command, or --space KEY".to_string();
    if !registered.is_empty() {
        let _ = write!(hint, " (registered here: {})", registered.join(", "));
    }
    Err(ConfedError::refused(
        "space_required",
        ExitCode::Usage,
        "this command is about one space, and none was named",
        Some(hint),
    ))
}

/// `DOCS:`, `DOCS` or a space URL → `DOCS`.
fn space_target(text: &str) -> Result<String> {
    let no_space = || {
        ConfedError::usage_with_hint(
            format!("`{text}` names no space"),
            "write the space as `KEY:` (DOCS:), or pass --space KEY",
        )
    };
    if pageref::is_url(text) {
        return match pageref::parse(text).map(|parsed| parsed.target) {
            Some(UrlRef::Space { space }) => Ok(space),
            _ => Err(no_space()),
        };
    }
    let key = text.strip_suffix(':').unwrap_or(text).trim();
    if key.is_empty() || key.contains([':', '/', ' ']) {
        return Err(no_space());
    }
    Ok(key.to_string())
}

/// `grant` and `revoke` take the subject and, optionally, the space as `KEY:`.
/// Written the other way round they mean the same: only one of the two can
/// name somebody.
fn subject_and_space<'a>(subject: &'a str, target: Option<&'a str>) -> (&'a str, Option<&'a str>) {
    match target {
        Some(other) if parse_subject(subject).is_err() && parse_subject(other).is_ok() => {
            (other, Some(subject))
        }
        _ => (subject, target),
    }
}

/// The administration half of `client`, or why it has none.
fn admin(client: &Arc<dyn ConfluenceClient>) -> Result<&dyn AdminClient> {
    client.admin().ok_or_else(|| {
        ConfedError::from(confed_api::ApiError::unsupported(
            client.flavor(),
            "administration",
        ))
    })
}

/// A dry run is refused what the real run would be: on Cloud, accounts are
/// the organization's, not Confluence's to create, change or delete (exit 9).
fn cloud_refuses_users(client: &Arc<dyn ConfluenceClient>, operation: &str) -> Result<()> {
    if client.flavor() == confed_api::Flavor::Cloud {
        return Err(confed_api::ApiError::unsupported(
            client.flavor(),
            confed_cloud::organization_only_operation(operation),
        )
        .into());
    }
    Ok(())
}

/// `group:NAME`, `user:NAME` or `anonymous`.
fn parse_subject(text: &str) -> Result<Subject> {
    let hint =
        "name it group:NAME, user:NAME (username on Data Center, account id on Cloud) or anonymous";
    if text.eq_ignore_ascii_case("anonymous") {
        return Ok(Subject::Anonymous);
    }
    match text.split_once(':') {
        Some((kind, name)) if !name.is_empty() => match kind.to_ascii_lowercase().as_str() {
            "group" => Ok(Subject::Group(name.to_string())),
            "user" => Ok(Subject::User(name.to_string())),
            _ => Err(ConfedError::usage_with_hint(
                format!("`{text}` names nobody"),
                hint,
            )),
        },
        _ => Err(ConfedError::usage_with_hint(
            format!("`{text}` names nobody"),
            hint,
        )),
    }
}

/// Checked against what this flavor's API takes, before anything is sent.
fn parse_operations(client: &dyn ConfluenceClient, ops: &[String]) -> Result<Vec<SpaceOperation>> {
    let flavor = client.flavor();
    let valid = || {
        SpaceOperation::valid_for(flavor)
            .iter()
            .map(|(t, k)| format!("{t}:{k}"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let mut out: Vec<SpaceOperation> = Vec::new();
    for text in ops.iter().filter(|o| !o.trim().is_empty()) {
        let op = SpaceOperation::parse(text).map_err(|e| ConfedError::usage(e.to_string()))?;
        if !op.is_valid_for(flavor) {
            return Err(ConfedError::usage_with_hint(
                format!("{flavor} has no space permission {op}"),
                format!("the operations are: {}", valid()),
            ));
        }
        if !out.contains(&op) {
            out.push(op);
        }
    }
    if out.is_empty() {
        return Err(ConfedError::usage_with_hint(
            "no operation given",
            format!("pass --op, one of: {}", valid()),
        ));
    }
    Ok(out)
}

fn require_roles(mode: RoleMode, what: &str) -> Result<()> {
    if mode.assigns_roles() {
        return Ok(());
    }
    Err(ConfedError::Unsupported(format!(
        "{what}: this site grants space permissions, not roles; use --op instead of --role"
    )))
}

fn require_permissions(mode: RoleMode, what: &str) -> Result<()> {
    if mode.grants_permissions() {
        return Ok(());
    }
    Err(ConfedError::Unsupported(format!(
        "{what}: this site assigns space roles instead; use --role (see `confed admin perms roles`)"
    )))
}

fn list_operations(operations: &[SpaceOperation]) -> String {
    operations
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(", ")
}

fn operations_json(operations: &[SpaceOperation]) -> Vec<String> {
    operations.iter().map(ToString::to_string).collect()
}

/// A subject as the command line names it: `group:NAME`, `user:NAME`,
/// `anonymous`.
fn subject_arg_of(subject: &Subject) -> String {
    match subject {
        Subject::Group(name) => format!("group:{name}"),
        Subject::User(name) => format!("user:{name}"),
        Subject::Anonymous => "anonymous".to_string(),
    }
}

/// A listed principal as a SUBJECT argument names it, so that what a listing
/// prints can be given back to `grant`, `revoke` or `--subject`: a group by
/// name, a user by username on Data Center and by account id on Cloud. A
/// user the server no longer knows is left with the userkey it listed.
fn subject_arg(principal: &Principal) -> String {
    let first = |names: [&Option<String>; 3]| {
        names
            .into_iter()
            .flatten()
            .next()
            .cloned()
            .unwrap_or_default()
    };
    match principal.kind {
        PrincipalKind::Anonymous => "anonymous".to_string(),
        PrincipalKind::Group => {
            format!("group:{}", first([&principal.name, &principal.id, &None]))
        }
        PrincipalKind::User => {
            format!(
                "user:{}",
                first([&principal.username, &principal.id, &principal.name])
            )
        }
        PrincipalKind::Other => format!("other:{}", first([&principal.id, &principal.name, &None])),
    }
}

/// [`subject_arg`], with a person's name beside it for a reader.
fn subject_label(principal: &Principal) -> String {
    let arg = subject_arg(principal);
    match (&principal.kind, &principal.name) {
        (PrincipalKind::User, Some(name)) if !arg.ends_with(&format!(":{name}")) => {
            format!("{arg} ({name})")
        }
        _ => arg,
    }
}

/// Whether a listed principal is the subject the command line named.
fn is_subject(principal: &Principal, subject: &Subject) -> bool {
    let is = |held: &Option<String>, wanted: &str| held.as_deref() == Some(wanted);
    match subject {
        Subject::Anonymous => principal.kind == PrincipalKind::Anonymous,
        Subject::Group(name) => {
            principal.kind == PrincipalKind::Group
                && (is(&principal.name, name) || is(&principal.id, name))
        }
        Subject::User(user) => {
            principal.kind == PrincipalKind::User
                && (principal
                    .username
                    .as_deref()
                    .is_some_and(|u| u.eq_ignore_ascii_case(user))
                    || is(&principal.id, user))
        }
    }
}

/// The operations `subject` holds in `space`, read from the server: after a
/// change, what the change came to.
async fn read_held(
    client: &Arc<dyn ConfluenceClient>,
    space: &str,
    subject: &Subject,
) -> Result<Vec<SpaceOperation>> {
    let permissions = admin(client)?.space_permissions(space).await?;
    Ok(operations_of(&permissions, subject))
}

/// What `subject` holds among `permissions`, each operation once.
fn operations_of(permissions: &[SpacePermission], subject: &Subject) -> Vec<SpaceOperation> {
    let mut held: Vec<SpaceOperation> = Vec::new();
    for permission in permissions
        .iter()
        .filter(|p| is_subject(&p.principal, subject))
    {
        if !held.contains(&permission.operation) {
            held.push(permission.operation.clone());
        }
    }
    held
}

fn holds_line(who: &Subject, space: &str, held: &[SpaceOperation]) -> String {
    if held.is_empty() {
        format!("Nothing is held by {who} in {space} now.\n")
    } else {
        format!("Now held by {who} in {space}: {}\n", list_operations(held))
    }
}

/// What one subject holds in a space: its operations, in the order the
/// server lists them, and its role on a site that assigns them.
struct Holding {
    principal: Principal,
    operations: Vec<SpaceOperation>,
    role: Option<String>,
}

/// A space's permissions and role assignments, one entry per subject.
fn holdings(permissions: &[SpacePermission], assignments: &[RoleAssignment]) -> Vec<Holding> {
    fn entry<'a>(held: &'a mut Vec<Holding>, principal: &Principal) -> &'a mut Holding {
        let same = |h: &Holding| {
            h.principal.kind == principal.kind
                && h.principal.id == principal.id
                && (principal.id.is_some() || h.principal.name == principal.name)
        };
        let at = held.iter().position(same).unwrap_or_else(|| {
            held.push(Holding {
                principal: principal.clone(),
                operations: Vec::new(),
                role: None,
            });
            held.len() - 1
        });
        &mut held[at]
    }
    let mut held = Vec::new();
    for permission in permissions {
        let operations = &mut entry(&mut held, &permission.principal).operations;
        if !operations.contains(&permission.operation) {
            operations.push(permission.operation.clone());
        }
    }
    for assignment in assignments {
        entry(&mut held, &assignment.principal).role = Some(assignment.role_id.clone());
    }
    held
}

/// One subject of `perms list --compact`.
fn holding_json(holding: &Holding, role: Option<&str>) -> Value {
    let principal = &holding.principal;
    let mut entry = json!({
        "subject": subject_arg(principal),
        "type": principal.kind.as_str(),
        "id": principal.id,
        "name": principal.name,
        "operations": operations_json(&holding.operations),
    });
    if let Some(username) = &principal.username {
        entry["username"] = json!(username);
    }
    if let Some(id) = &holding.role {
        entry["role_id"] = json!(id);
        entry["role"] = json!(role);
    }
    entry
}

// --------------------------------------------------------------- helpers ---

/// Ask on a terminal unless --yes; without one, go ahead, as `comment rm` does.
fn confirmed(ctx: &Context, question: &str) -> Result<bool> {
    if ctx.global.yes || !ctx.is_interactive() {
        return Ok(true);
    }
    crate::prompt::confirm(question, false)
}

fn planned(action: &str, steps: &[String]) -> Output {
    let mut human = String::from("Would:\n");
    for step in steps {
        let _ = writeln!(human, "  {step}");
    }
    human.push_str("Nothing was sent (--dry-run).\n");
    Output::new(
        json!({ "action": action, "dry_run": true, "planned": steps }),
        human,
    )
}

fn done(action: &str, fields: Value, human: String) -> Output {
    let mut result = json!({ "action": action, "dry_run": false });
    if let (Some(map), Value::Object(extra)) = (result.as_object_mut(), fields) {
        map.extend(extra);
    }
    Output::new(result, human)
}

fn cancelled(action: &str) -> Output {
    Output::new(
        json!({ "action": action, "dry_run": false, "cancelled": true }),
        "Cancelled: nothing was changed.\n".to_string(),
    )
}

fn user_json(user: &User) -> Value {
    json!({
        "display_name": user.display_name,
        "username": user.username,
        "userkey": user.user_key,
        "account_id": user.account_id,
        "email": user.email,
    })
}

fn group_json(group: &Group) -> Value {
    json!({ "name": group.name, "id": group.id })
}

fn principal_json(principal: &Principal) -> Value {
    let mut subject =
        json!({ "type": principal.kind.as_str(), "id": principal.id, "name": principal.name });
    if let Some(username) = &principal.username {
        subject["username"] = json!(username);
    }
    subject
}

fn capitalize(word: &str) -> String {
    let mut chars = word.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_space_is_named_by_key_or_url() {
        assert_eq!(space_target("DOCS:").unwrap(), "DOCS");
        assert_eq!(space_target("DOCS").unwrap(), "DOCS");
        assert_eq!(space_target("~alice:").unwrap(), "~alice");
        assert_eq!(
            space_target("https://wiki.example.test/display/ENG").unwrap(),
            "ENG"
        );
        for bad in [":", "DOCS:Team Handbook.md", "group:writers", ""] {
            assert_eq!(
                space_target(bad).unwrap_err().exit_code(),
                ExitCode::Usage,
                "{bad}"
            );
        }
    }

    #[test]
    fn a_subject_and_a_space_are_told_apart_in_either_order() {
        assert_eq!(
            subject_and_space("group:writers", None),
            ("group:writers", None)
        );
        assert_eq!(
            subject_and_space("group:writers", Some("DOCS:")),
            ("group:writers", Some("DOCS:"))
        );
        assert_eq!(
            subject_and_space("DOCS:", Some("group:writers")),
            ("group:writers", Some("DOCS:"))
        );
        assert_eq!(
            subject_and_space("anonymous", Some("DOCS")),
            ("anonymous", Some("DOCS"))
        );
    }
}
