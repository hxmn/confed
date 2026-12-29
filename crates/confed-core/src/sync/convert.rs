use super::inline_marks::inline_marks_for;
use crate::error::Result;
use crate::paths;
use crate::state::hash_str;
use crate::workspace::Workspace;
use confed_converter::{marks, ConvertOptions};
use std::collections::HashMap;
use std::hash::BuildHasher;
use std::sync::Arc;

/// How a comment on the page at `page_path` is converted: in the page's context, so mentions
/// and page links work in it as they do in the page.
///
/// # Errors
///
/// The state database cannot be read.
pub fn comment_convert_options(ws: &Workspace, page_path: &str) -> Result<ConvertOptions> {
    let mut opts = page_convert_options(ws, page_path)?;
    opts.inline_marks.clear();
    Ok(opts)
}

/// How the page at `page_path` is converted, from what the workspace knows.
///
/// Every caller must use this or [`ConvertContext::options`]: the same storage rendered with
/// other options is other Markdown, which shows up as changes the user never made.
///
/// # Errors
///
/// The state database cannot be read. The page is then not rendered at all, rather than with
/// every link broken.
pub fn page_convert_options(ws: &Workspace, page_path: &str) -> Result<ConvertOptions> {
    let cached = ConvertContext::cached(ws)?;
    let mut opts = cached.ctx.options(page_path, &cached.links);
    if let Some(record) = ws.state().get_page_by_path(page_path)? {
        opts.inline_marks = inline_marks_for(ws, &record.page_id)?;
    }
    Ok(opts)
}

/// A stored body rendered for comparison with a page file's body, both without comment marks
/// (ADR-0017 §3). Anything that compares the two goes through here.
///
/// # Errors
///
/// The storage is not markup the converter can read.
pub fn comparable_markdown(storage: &str, opts: &ConvertOptions) -> Result<String> {
    let markdown = confed_converter::storage_to_markdown(storage, opts)?.markdown;
    Ok(marks::strip(&markdown).body)
}

/// What converting any page of a workspace depends on beyond the page itself: titles, people,
/// the site. Load it once for an operation over many pages.
#[derive(Clone, Debug, Default)]
pub struct ConvertContext {
    pub(super) titles: HashMap<String, String>,
    /// The people this workspace has resolved, by id. A mention of anyone else keeps its
    /// storage markup.
    pub users: HashMap<String, confed_converter::UserLink>,
    pub(super) space_key: String,
    pub(super) base_url: String,
}

/// A [`ConvertContext`] with the links it was built beside, as of one state of the index.
#[derive(Debug)]
pub struct CachedContext {
    generation: u64,
    pub(crate) ctx: Arc<ConvertContext>,
    pub(crate) links: Arc<HashMap<String, String>>,
}

impl ConvertContext {
    pub(crate) fn cached(ws: &Workspace) -> Result<CachedContext> {
        let generation = ws.state().index_generation();
        if let Some(cached) = ws.convert_cache.borrow().as_ref() {
            if cached.generation == generation {
                return Ok(CachedContext {
                    generation,
                    ctx: cached.ctx.clone(),
                    links: cached.links.clone(),
                });
            }
        }
        let ctx = ConvertContext::load(ws)?;
        let links = ctx.base_links(ws)?;
        let fresh = CachedContext {
            generation,
            ctx: Arc::new(ctx),
            links: Arc::new(links),
        };
        *ws.convert_cache.borrow_mut() = Some(CachedContext {
            generation,
            ctx: fresh.ctx.clone(),
            links: fresh.links.clone(),
        });
        Ok(fresh)
    }

    /// Reads the context as the workspace's state has it now.
    ///
    /// # Errors
    ///
    /// The state database cannot be read.
    pub fn load(ws: &Workspace) -> Result<Self> {
        let state = ws.state();
        let mut titles: HashMap<String, String> = state
            .remote_index()?
            .into_iter()
            .filter(|r| !r.deleted)
            .map(|r| (r.page_id, r.title))
            .collect();
        // The server's title before the base's, which may lag a rename (ADR-0021#d105)
        for page in state.page_index()? {
            titles.entry(page.page_id).or_insert(page.title);
        }
        let users = state
            .all_users()?
            .into_iter()
            .map(|u| {
                (
                    u.id.clone(),
                    confed_converter::UserLink {
                        display_name: u.display_name,
                        profile_url: u.profile_url,
                        id_attr: confed_converter::UserIdAttr::parse(&u.id_attr)
                            .unwrap_or_default(),
                        id_value: u.id,
                    },
                )
            })
            .collect();
        Ok(Self {
            titles,
            users,
            space_key: ws.space_key().unwrap_or_default(),
            base_url: ws.base_url()?.unwrap_or_default(),
        })
    }

    /// Page id to file path: where each page's file is, or for a page without one, where pull
    /// would put it.
    ///
    /// # Errors
    ///
    /// The state database cannot be read.
    pub fn base_links(&self, ws: &Workspace) -> Result<HashMap<String, String>> {
        let state = ws.state();
        let base = state.all_pages()?;
        let mut links: HashMap<String, String> =
            paths::plan_from_records(&state.all_remote()?, &base)
                .into_iter()
                .map(|(id, placement)| (id, placement.path))
                .collect();
        links.extend(base.into_iter().map(|p| (p.page_id, p.local_path)));
        Ok(links)
    }

    /// Options for the page whose file is `path`, which can link to the pages in `links` (page
    /// id to file path).
    #[must_use]
    pub fn options(&self, path: &str, links: &HashMap<String, String>) -> ConvertOptions {
        let mut page_links = confed_converter::PageLinks {
            by_id: links
                .iter()
                .map(|(id, target)| (id.clone(), paths::relative_link(path, target)))
                .collect(),
            ..Default::default()
        };
        let link_targets = page_links
            .by_id
            .iter()
            .map(|(id, link)| (link.clone(), confed_converter::PageTarget::Id(id.clone())))
            .collect();
        for (id, title) in &self.titles {
            if let Some(link) = page_links.by_id.get(id).cloned() {
                page_links
                    .by_space_title
                    .entry((self.space_key.clone(), title.clone()))
                    .or_insert_with(|| link.clone());
                page_links.by_title.entry(title.clone()).or_insert(link);
            }
        }
        ConvertOptions {
            attachment_dir: paths::sidecar_ref(path),
            page_links,
            link_targets,
            page_titles: self.titles.clone(),
            base_url: self.base_url.clone(),
            space_key: self.space_key.clone(),
            users: self.users.clone(),
            inline_marks: HashMap::new(),
        }
    }
}

pub(super) struct Rendering {
    pub(super) links: HashMap<String, String>,
    pub(super) ctx: ConvertContext,
}

impl Rendering {
    pub(super) fn options(&self, path: &str) -> ConvertOptions {
        self.ctx.options(path, &self.links)
    }
}

/// Fingerprint of everything a page's Markdown is rendered from: the converter's version, the
/// storage and the names of the people it mentions. A page whose stored key differs needs
/// rendering again.
#[must_use]
pub fn render_key<S: BuildHasher>(
    storage: &str,
    users: &HashMap<String, confed_converter::UserLink, S>,
) -> String {
    let mut parts = vec![format!("converter={}", confed_converter::CONVERTER_VERSION)];
    let mut mentioned: Vec<String> = confed_converter::user_references(storage)
        .into_iter()
        .map(|(_, id)| match users.get(&id) {
            Some(user) => format!("{id}={}|{}", user.display_name, user.profile_url),
            None => format!("{id}=unresolved"),
        })
        .collect();
    mentioned.sort();
    parts.extend(mentioned);
    hash_str(&parts.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{now, PageRecord, SyncState};

    #[test]
    fn the_conversion_context_is_rebuilt_when_its_index_moves() {
        let dir = tempfile::tempdir().unwrap();
        let ws = Workspace::create(dir.path()).unwrap();
        let record = |id: &str, title: &str, path: &str| PageRecord {
            page_id: id.into(),
            title: title.into(),
            slug: title.into(),
            local_path: path.into(),
            parent_id: None,
            position: None,
            version: 1,
            status: "current".into(),
            labels: Vec::new(),
            author: None,
            created_at: None,
            updated_at: None,
            storage_body: "<p>x</p>".into(),
            storage_hash: hash_str("<p>x</p>"),
            markdown_hash: String::new(),
            block_map: None,
            sync_state: SyncState::Clean,
            synced_at: now(),
            render_key: String::new(),
        };
        ws.state()
            .upsert_page(&record("1001", "Team Handbook", "Team Handbook.md"))
            .unwrap();
        let opts = page_convert_options(&ws, "Team Handbook.md").unwrap();
        assert_eq!(
            opts.page_titles.get("1001").map(String::as_str),
            Some("Team Handbook")
        );

        let before = ws.state().index_generation();
        let mut bumped = record("1001", "Team Handbook", "Team Handbook.md");
        bumped.version = 2;
        ws.state().upsert_page(&bumped).unwrap();
        assert_eq!(ws.state().index_generation(), before);

        ws.state()
            .upsert_page(&record("1001", "Onboarding", "Onboarding.md"))
            .unwrap();
        ws.state()
            .upsert_page(&record("1002", "Фраза", "Фраза.md"))
            .unwrap();
        let opts = page_convert_options(&ws, "Onboarding.md").unwrap();
        assert_eq!(
            opts.page_titles.get("1001").map(String::as_str),
            Some("Onboarding")
        );
        assert_eq!(
            opts.page_links.by_id.get("1002").map(String::as_str),
            Some("Фраза.md")
        );

        ws.state().set_meta("space_key", "ENG").unwrap();
        assert_eq!(
            page_convert_options(&ws, "Onboarding.md")
                .unwrap()
                .space_key,
            "ENG"
        );
    }
}
