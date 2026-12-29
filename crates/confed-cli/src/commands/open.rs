//! `confed open` — open a page in the browser, or just print its URL.

use crate::cli::OpenArgs;
use crate::context::Context;
use crate::output::Output;
use confed_api::PageId;
use confed_core::error::{ConfedError, Result};
use serde_json::json;

/// Open a page, or the space, in the browser. Only prints the URL with `--print`,
/// under `--json`, or when nobody is at a terminal. Needs no credential.
///
/// # Errors
///
/// `ConfedError::NotFound` when no such page is here, `ConfedError::State` when the
/// workspace records no base URL, `ConfedError::Io` when no browser can be started.
pub fn run(ctx: &mut Context, args: &OpenArgs) -> Result<Output> {
    let ws = ctx.workspace()?;
    let space_key = ws.space_key()?;
    let base_url = ws.base_url()?.ok_or_else(|| {
        ConfedError::state_with_hint(
            "this workspace records no base URL",
            "run `confed init` again, or `confed doctor`",
        )
    })?;
    let flavor = match ws.flavor()? {
        Some(flavor) => flavor,
        None => confed_api::guess_flavor(&base_url).unwrap_or(confed_api::Flavor::Cloud),
    };
    let client = ctx.client_for(flavor, &base_url, confed_api::Auth::None)?;

    let url = match &args.page {
        Some(reference) => {
            let page_id = ctx.resolve_page(reference)?;
            client.page_url(&PageId::new(&page_id), &space_key)
        }
        None => format!("{}/spaces/{space_key}", client.base_url()),
    };

    let print_only = args.print || ctx.global.json || !ctx.is_interactive();
    if print_only {
        return Ok(Output::new(
            json!({ "url": url, "opened": false }),
            format!("{url}\n"),
        ));
    }

    launch(&url)?;
    Ok(Output::new(
        json!({ "url": url, "opened": true }),
        format!("Opened {url}\n"),
    ))
}

fn launch(url: &str) -> Result<()> {
    let opener = if cfg!(target_os = "macos") {
        "open"
    } else if cfg!(target_os = "windows") {
        "explorer"
    } else {
        "xdg-open"
    };
    std::process::Command::new(opener)
        .arg(url)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| {
            ConfedError::io(
                format!("launching {opener} (try --print to get the URL)"),
                e,
            )
        })?;
    Ok(())
}
