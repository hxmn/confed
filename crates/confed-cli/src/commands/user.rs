//! `confed user search` — find people, for writing mentions.

use crate::cli::UserCommand;
use crate::context::Context;
use crate::output::Output;
use anyhow::Context as _;
use serde_json::json;
use std::fmt::Write;

/// Run `confed user`.
///
/// # Errors
///
/// Returns an error when the server cannot be reached, or it refuses the credential.
pub async fn run(ctx: &mut Context, command: &UserCommand) -> anyhow::Result<Output> {
    let UserCommand::Search { query, limit } = command;
    let client = ctx.build_client()?;
    let people = client
        .search_users(query, *limit)
        .await
        .context("searching for people")?;

    let mut human = String::new();
    let mut entries = Vec::new();
    for user in &people {
        // Mentions carry a userkey on Data Center, an account id on Cloud (SPEC-0001#s20)
        let mention = match (&user.user_key, &user.account_id) {
            (Some(key), _) => Some(format!("[@{}](user:{key})", user.display_name)),
            (None, Some(id)) => Some(format!("[@{}](user:account-id={id})", user.display_name)),
            _ => None,
        };
        let _ = writeln!(
            human,
            "{:<28} {:<20} {}",
            user.display_name,
            user.username.clone().unwrap_or_default(),
            ctx.style.dim(mention.as_deref().unwrap_or(""))
        );
        entries.push(json!({
            "display_name": user.display_name,
            "username": user.username,
            "userkey": user.user_key,
            "account_id": user.account_id,
            "mention": mention,
        }));
    }
    if entries.is_empty() {
        let _ = writeln!(human, "Nobody matches \"{query}\".");
    }
    Ok(Output::new(
        json!({ "query": query, "users": entries }),
        human,
    ))
}
