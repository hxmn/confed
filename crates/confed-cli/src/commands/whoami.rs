//! `confed whoami` — verify credentials and report what the server supports.

use crate::context::Context;
use crate::output::Output;
use anyhow::Context as _;
use serde_json::json;
use std::fmt::Write;

/// Run `confed whoami`.
///
/// # Errors
///
/// Returns an error when the server cannot be reached, or it refuses the credential.
pub async fn run(ctx: &mut Context, args: &crate::cli::WhoamiArgs) -> anyhow::Result<Output> {
    let client = ctx.build_client()?;
    let user = client
        .whoami()
        .await
        .context("asking who the credential belongs to")?;
    let caps = client.capabilities();

    let mut human = String::new();
    let _ = writeln!(human, "{}", ctx.style.bold(&user.display_name));
    if let Some(email) = &user.email {
        let _ = writeln!(human, "  email       {email}");
    }
    // Only Data Center reports its version (SPEC-0001#s21)
    let server_version = client.server_version().await.ok().flatten();
    let _ = writeln!(
        human,
        "  server      {} ({}{})",
        client.base_url(),
        caps.flavor,
        server_version
            .as_deref()
            .map(|v| format!(" {v}"))
            .unwrap_or_default()
    );
    let _ = writeln!(
        human,
        "  inline comments  {}",
        if caps.inline_comment_create {
            "create + resolve"
        } else {
            "read only"
        }
    );

    // The probe is a write request, so it runs only when asked (ADR-0013#d60)
    let moves = if args.probe_move {
        let moves = match crate::commands::doctor::probe_page(ctx) {
            Some(page) => client
                .probe_move(&page)
                .await
                .unwrap_or(confed_api::Probe::Unknown),
            None => confed_api::Probe::Unknown,
        };
        let _ = writeln!(human, "  move between spaces  {}", moves.as_str());
        Some(moves.as_str())
    } else {
        None
    };

    if let Ok(Some((store, _))) = ctx.session_store() {
        let _ = store.mark_verified();
    }

    let mut result = json!({
        "user": {
            "account_id": user.account_id,
            "username": user.username,
            "display_name": user.display_name,
            "email": user.email,
        },
        "base_url": client.base_url(),
        "flavor": caps.flavor.as_str(),
        "server_version": server_version,
        "capabilities": {
            "inline_comment_create": caps.inline_comment_create,
            "comment_resolve": caps.comment_resolve,
            "adf": caps.adf,
            "max_request_concurrency": caps.max_request_concurrency,
        },
    });
    if let Some(moves) = moves {
        result["capabilities"]["move_between_spaces"] = json!(moves);
    }
    Ok(Output::new(result, human))
}
