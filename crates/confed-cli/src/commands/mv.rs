//! `confed mv` — rename, move, or reorder a page.

use crate::cli::MvArgs;
use crate::context::Context;
use crate::output::Output;
use anyhow::Context as _;
use confed_core::error::{ConfedError, Result};
use confed_core::local::{self, LocalMove};
use confed_core::sync::PushOptions;
use serde_json::json;

/// The move on disk, and what it would reorder: everything `confed mv` does
/// before the server, with no credential needed.
struct Planned {
    page_id: String,
    moved: LocalMove,
    reorder: Reorder,
}

/// What a move does to the page's place among its siblings.
#[derive(Clone)]
enum Reorder {
    NotAsked,
    AlreadyThere,
    To(ReorderTarget),
}

impl From<Option<ReorderTarget>> for Reorder {
    fn from(target: Option<ReorderTarget>) -> Self {
        target.map_or(Reorder::AlreadyThere, Reorder::To)
    }
}

fn move_locally(ctx: &mut Context, args: &MvArgs) -> Result<Planned> {
    if let Some(destination) = &args.destination {
        refuse_other_space(ctx, &args.source, destination)?;
    }
    let page_id = ctx.resolve_page(&args.source)?;

    // Sibling order lives only on the server (SPEC-0001#s18)
    let reorder = args.before.is_some() || args.after.is_some() || args.position.is_some();
    if reorder && !args.push {
        return Err(ConfedError::usage_with_hint(
            "the order of pages lives on the server, and `confed push` does not carry it",
            "add --push to reorder on the server now",
        ));
    }

    let ws = ctx.workspace()?;
    let moved = if let Some(destination) = &args.destination {
        let target = ctx.workspace_path(destination);
        let into = destination.ends_with('/')
            || destination.ends_with('\\')
            || (!confed_core::paths::is_markdown(&target) && ws.absolute(&target).is_dir());
        let target = match ws.state().get_page(&page_id)?.filter(|_| into) {
            Some(record) => {
                let name = record
                    .local_path
                    .rsplit('/')
                    .next()
                    .unwrap_or_default()
                    .to_string();
                let dir = target.trim_end_matches('/');
                if dir.is_empty() {
                    name
                } else {
                    format!("{dir}/{name}")
                }
            }
            None => target,
        };
        local::move_page(ws, &page_id, &target, args.rename_title)?
    } else {
        let record = ws
            .state()
            .get_page(&page_id)?
            .ok_or_else(|| ConfedError::NotFound(format!("no page {}", args.source)))?;
        LocalMove {
            page_id: page_id.clone(),
            from: record.local_path.clone(),
            to: record.local_path,
            title_changed: false,
            parent_changed: false,
        }
    };
    let reorder = if reorder {
        reorder_target(ctx, &page_id, args)?.into()
    } else {
        Reorder::NotAsked
    };
    Ok(Planned {
        page_id,
        moved,
        reorder,
    })
}

fn result(planned: &Planned, pushed: bool, reordered: bool) -> serde_json::Value {
    let m = &planned.moved;
    json!({
        "page_id": planned.page_id,
        "from": m.from,
        "to": m.to,
        "title_changed": m.title_changed,
        "parent_changed": m.parent_changed,
        "pushed": pushed,
        "reordered": reordered,
    })
}

/// `confed mv` without `--push`: the files move, and the next push sends it.
///
/// # Errors
///
/// Returns an error when the page is not known, the destination is taken, or a file
/// cannot be moved.
pub fn run(ctx: &mut Context, args: &MvArgs) -> anyhow::Result<Output> {
    let planned = move_locally(ctx, args)?;
    let human = format!(
        "Moved {} -> {}\n{}",
        planned.moved.from,
        planned.moved.to,
        ctx.style
            .dim("Run `confed push` to apply it on the server.\n")
    );
    Ok(Output::new(result(&planned, false, false), human))
}

/// `confed mv --push`: the same, then applied on the server.
///
/// # Errors
///
/// Returns an error when the page cannot be moved here or on the server.
pub async fn run_and_push(ctx: &mut Context, args: &MvArgs) -> anyhow::Result<Output> {
    let planned = move_locally(ctx, args)?;
    let new_path = planned.moved.to.clone();
    let page_id = planned.page_id.clone();
    let asked_to_reorder = !matches!(planned.reorder, Reorder::NotAsked);

    let mut human = format!("Moved {} -> {new_path}\n", planned.moved.from);
    let mut warnings = Vec::new();
    let client = ctx.build_client()?;
    let engine = ctx.engine(client.clone())?;
    let ws = ctx.workspace_mut()?;
    let _lock = ws.lock()?;
    let outcome = engine
        .push(
            ws,
            &PushOptions {
                scope: vec![new_path.clone()],
                ..Default::default()
            },
        )
        .await
        .context("pushing changes")?;
    if let Some(refused) = outcome.cross_space.first().or(outcome.skipped.first()) {
        return Err(ConfedError::state(format!("{}: {}", refused.path, refused.reason)).into());
    }
    if let Some(failed) = outcome.failed.first() {
        return Err(ConfedError::Other(format!("{}: {}", failed.page_id, failed.error)).into());
    }
    let pushed = !outcome.pushed.is_empty() || !outcome.created.is_empty();
    let mut reordered = false;
    let reorder = match (args.position, &planned.reorder) {
        (Some(index), Reorder::AlreadyThere | Reorder::To(_)) => {
            let ws = ctx.workspace()?;
            let space = confed_api::SpaceId {
                key: ws.space_key()?,
                numeric: ws.space_numeric_id()?,
            };
            position_target_now(&client, &space, &page_id, index)
                .await?
                .into()
        }
        (_, planned) => planned.clone(),
    };
    if let Reorder::To(target) = &reorder {
        client
            .move_page(
                &confed_api::PageId::new(&page_id),
                &target.parent,
                target.position,
            )
            .await
            .context("moving the page")?;
        reordered = true;
        if client.flavor() == confed_api::Flavor::DataCenter {
            warnings.push(
                "Data Center does not report the order of pages, so confed cannot read it \
                 back; check it in the browser"
                    .to_string(),
            );
        }
    }
    human.push_str(match (pushed, reordered) {
        (_, true) => "Applied on the server, and reordered there.\n",
        (true, false) => "Applied on the server.\n",
        (false, false) if asked_to_reorder => "Already in that place; nothing to send.\n",
        (false, false) => "Nothing to send to the server.\n",
    });

    Ok(Output::new(result(&planned, pushed, reordered), human).warn_all(warnings))
}

/// Where a reorder puts the page: before or after a sibling, as the server
/// takes it. `None` when `--position` is past the last sibling and the page
/// is already last, or it has no siblings.
#[derive(Clone)]
struct ReorderTarget {
    parent: confed_api::PageId,
    position: confed_api::Position,
}

fn reorder_target(ctx: &Context, page_id: &str, args: &MvArgs) -> Result<Option<ReorderTarget>> {
    let ws = ctx.workspace()?;
    let parent_of = |id: &str| -> Result<Option<String>> {
        Ok(ws.state().get_remote(id)?.and_then(|r| r.parent_id))
    };
    let numeric = |id: &str| {
        id.parse::<u64>().map_err(|_| {
            ConfedError::usage(format!("page id {id} is not a number the server takes"))
        })
    };
    let parent = |id: &str| -> Result<confed_api::PageId> {
        Ok(confed_api::PageId::new(parent_of(id)?.unwrap_or_default()))
    };
    if let Some(before) = &args.before {
        let sibling = ctx.resolve_page(before)?;
        return Ok(Some(ReorderTarget {
            parent: parent(&sibling)?,
            position: confed_api::Position::Before(numeric(&sibling)?),
        }));
    }
    if let Some(after) = &args.after {
        let sibling = ctx.resolve_page(after)?;
        return Ok(Some(ReorderTarget {
            parent: parent(&sibling)?,
            position: confed_api::Position::After(numeric(&sibling)?),
        }));
    }
    let Some(index) = args.position else {
        return Ok(None);
    };
    let own_parent = parent_of(page_id)?;
    let contained = confed_core::sync::contained_pages(ws)?;
    let listed: Vec<Listed> = ws
        .state()
        .all_remote()?
        .into_iter()
        .filter(|r| !r.deleted)
        .map(|r| Listed {
            contained: contained.contains(&r.page_id),
            page_id: r.page_id,
            parent_id: r.parent_id,
            position: r.position,
            title: r.title,
        })
        .collect();
    position_target(page_id, own_parent.as_deref(), &listed, index)
}

/// One page of a listing, as `--position` reads it.
struct Listed {
    page_id: String,
    parent_id: Option<String>,
    position: Option<i64>,
    title: String,
    /// In a folder (or whiteboard, database) rather than under a page.
    contained: bool,
}

/// Where `--position index` puts a page among its siblings in `listed`:
/// before the one at that index, after the last, or nowhere when it has none.
fn position_target(
    page_id: &str,
    own_parent: Option<&str>,
    listed: &[Listed],
    index: i64,
) -> Result<Option<ReorderTarget>> {
    let numeric = |id: &str| {
        id.parse::<u64>().map_err(|_| {
            ConfedError::usage(format!("page id {id} is not a number the server takes"))
        })
    };
    let mut siblings: Vec<&Listed> = listed
        .iter()
        .filter(|r| r.parent_id.as_deref() == own_parent && r.page_id != page_id)
        .filter(|r| own_parent.is_some() || !r.contained)
        .collect();
    siblings.sort_by(|a, b| {
        a.position
            .cmp(&b.position)
            .then_with(|| a.title.cmp(&b.title))
    });
    let index = usize::try_from(index.max(0)).unwrap_or(0);
    let parent = confed_api::PageId::new(own_parent.unwrap_or_default());
    Ok(match (siblings.get(index), siblings.last()) {
        (Some(at), _) => Some(ReorderTarget {
            parent,
            position: confed_api::Position::Before(numeric(&at.page_id)?),
        }),
        (None, Some(last)) => Some(ReorderTarget {
            parent,
            position: confed_api::Position::After(numeric(&last.page_id)?),
        }),
        (None, None) => None,
    })
}

/// `--position` against the order the server has now — what a fetch saw may
/// be out of date — among the pages it lists as current.
async fn position_target_now(
    client: &std::sync::Arc<dyn confed_api::ConfluenceClient>,
    space: &confed_api::SpaceId,
    page_id: &str,
    index: i64,
) -> Result<Option<ReorderTarget>> {
    let summaries = client.list_pages(space).await?;
    let own_parent = summaries
        .iter()
        .find(|s| s.id.as_str() == page_id)
        .and_then(|s| s.parent_id.as_ref().map(|p| p.0.clone()));
    let listed: Vec<Listed> = summaries
        .into_iter()
        .map(|s| Listed {
            contained: s.container_parent.is_some(),
            page_id: s.id.0,
            parent_id: s.parent_id.map(|p| p.0),
            position: s.position,
            title: s.title,
        })
        .collect();
    position_target(page_id, own_parent.as_deref(), &listed, index)
}

/// A destination inside another workspace of the same instance root is a
/// move between spaces, which only `confed instance mv` makes: say how, with
/// the paths as that command takes them, and touch nothing (exit 2).
fn refuse_other_space(ctx: &Context, source: &str, destination: &str) -> Result<()> {
    let Ok(instance) = ctx.instance() else {
        return Ok(());
    };
    let ws = ctx.workspace()?;
    let own = ws.space_key()?;
    let (member, rest) = match crate::context::split_space_ref(destination) {
        Some((key, rest)) if !key.eq_ignore_ascii_case(&own) => match instance.member(key)? {
            Some(member) => (member, rest.to_string()),
            None => return Ok(()),
        },
        Some(_) => return Ok(()),
        None => {
            let mut absolute = std::path::PathBuf::new();
            for part in ctx.cwd.join(destination).components() {
                match part {
                    std::path::Component::ParentDir => {
                        absolute.pop();
                    }
                    std::path::Component::CurDir => {}
                    other => absolute.push(other),
                }
            }
            let Some(member) = instance.member_for_path(&absolute)? else {
                return Ok(());
            };
            if member.space_key.eq_ignore_ascii_case(&own) {
                return Ok(());
            }
            let dir = confed_core::instance::canonicalize_existing(&instance.member_dir(&member));
            let absolute = confed_core::instance::canonicalize_existing(&absolute);
            let rest = absolute
                .strip_prefix(&dir)
                .map(|p| p.to_string_lossy().replace('\\', "/"))
                .unwrap_or_default();
            (member, rest)
        }
    };
    let from = match ctx.resolve_page(source) {
        Ok(id) => ws
            .state()
            .get_page(&id)?
            .map_or_else(|| id.clone(), |p| format!("{own}:{}", p.local_path)),
        Err(_) => format!("{own}:{source}"),
    };
    let to = format!("{}:{rest}", member.space_key);
    Err(ConfedError::usage_with_hint(
        format!(
            "{destination} is in the workspace of space {}, not {own}: that is a move between \
             spaces",
            member.space_key
        ),
        format!(
            "from the instance root ({}), run: confed instance mv \"{from}\" \"{to}\" --dry-run",
            instance.root().display()
        ),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(id: &str, parent: Option<&str>, position: Option<i64>, title: &str) -> Listed {
        Listed {
            page_id: id.into(),
            parent_id: parent.map(str::to_string),
            position,
            title: title.into(),
            contained: false,
        }
    }

    /// The order is the positions the listing gives, not the titles; at the
    /// top, a page in a folder is no sibling.
    #[test]
    fn a_position_counts_in_the_listings_order() {
        let mut folder = page("9", None, Some(0), "Aardvark");
        folder.contained = true;
        let listed = vec![
            page("1", None, Some(2), "Alpha"),
            page("2", None, Some(1), "Zulu"),
            page("3", None, Some(3), "Mike"),
            page("4", None, Some(4), "Me"),
            folder,
        ];
        let at = |index| {
            position_target("4", None, &listed, index)
                .unwrap()
                .unwrap()
                .position
        };
        assert_eq!(at(0), confed_api::Position::Before(2), "Zulu comes first");
        assert_eq!(at(1), confed_api::Position::Before(1));
        assert_eq!(at(9), confed_api::Position::After(3));
    }
}
