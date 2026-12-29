use confed_api::{CommentKind, ConfluenceClient, Flavor, MockClient, MovePosition, SpaceId};
use confed_core::crossmove::{self, MovePlan, MoveRequest, OnConflict, SpaceRef};
use confed_core::instance::{Instance, Step};
use confed_core::sync::{PullOptions, SyncEngine};
use confed_core::workspace::Workspace;
use confed_core::worktree::{self, PageStanding};
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use crate::workspace_harness::Result;

pub(crate) const BASE: &str = "https://wiki.mock.test";

pub(crate) struct Harness {
    _dir: tempfile::TempDir,
    pub(crate) instance: Instance,
    pub(crate) mock: Arc<MockClient>,
    pub(crate) spaces: BTreeMap<String, Workspace>,
}

impl Harness {
    pub(crate) async fn new() -> Result<Self> {
        let dir = tempfile::tempdir()?;
        let instance = Instance::create(dir.path(), BASE, Flavor::DataCenter)?;
        let mock = Arc::new(MockClient::new(Flavor::DataCenter));
        seed_docs(&mock);
        seed_eng(&mock);

        let mut spaces = BTreeMap::new();
        for (key, numeric) in [("DOCS", "1001"), ("ENG", "2001")] {
            let path = dir.path().join(key);
            let ws = Workspace::create(&path)?;
            ws.state().set_meta("space_key", key)?;
            ws.state().set_meta("space_id", numeric)?;
            ws.state().set_meta("base_url", BASE)?;
            ws.state().set_meta("flavor", "datacenter")?;
            instance.add_member(key, Some(numeric), key)?;
            spaces.insert(key.to_string(), ws);
        }
        let mut h = Self {
            _dir: dir,
            instance,
            mock,
            spaces,
        };
        h.pull("DOCS").await?;
        h.pull("ENG").await?;
        Ok(h)
    }

    pub(crate) fn client(&self) -> Arc<dyn ConfluenceClient> {
        self.mock.clone()
    }

    fn space(&self, key: &str) -> Result<&Workspace> {
        self.spaces
            .get(key)
            .ok_or_else(|| format!("no workspace for {key}").into())
    }

    pub(crate) fn engine(&self, key: &str) -> Result<SyncEngine> {
        let id = SpaceId {
            key: key.into(),
            numeric: self.space(key)?.space_numeric_id()?,
        };
        Ok(SyncEngine::new(self.client(), id, 2))
    }

    pub(crate) async fn pull(&mut self, key: &str) -> Result {
        let engine = self.engine(key)?;
        let ws = self.spaces.get_mut(key).ok_or("no such workspace")?;
        engine.pull(ws, &PullOptions::everything()).await?;
        Ok(())
    }

    pub(crate) fn read(&self, key: &str, path: &str) -> Result<String> {
        std::fs::read_to_string(self.space(key)?.absolute(path))
            .map_err(|e| format!("{key}:{path}: {e}").into())
    }

    pub(crate) async fn plan(&self, request: &MoveRequest) -> confed_core::Result<MovePlan> {
        crossmove::plan(&self.client(), &self.spaces, request).await
    }

    pub(crate) async fn run(&mut self, request: &MoveRequest) -> Result<(String, MovePlan)> {
        let mut plan = self.plan(request).await?;
        let id = self
            .instance
            .journal_begin(crossmove::OP, &serde_json::to_value(&plan)?)?;
        let client = self.client();
        crossmove::execute(
            &self.instance,
            &id,
            &client,
            &mut self.spaces,
            &mut plan,
            Step::Planned,
            2,
        )
        .await?;
        Ok((id, plan))
    }

    pub(crate) fn clean(&self, key: &str) -> Result<bool> {
        let scan = worktree::scan(self.space(key)?)?;
        Ok(scan.pages.iter().all(PageStanding::is_clean))
    }
}

fn seed_docs(mock: &MockClient) {
    mock.seed_page("1001", "Team Handbook", None, "<p>Welcome to the team.</p>");
    mock.set_homepage("DOCS", "1001");
    mock.seed_page(
        "1002",
        "Onboarding",
        Some("1001"),
        r#"<p>Start with <ac:link><ri:page ri:content-title="Team Handbook" /></ac:link>, then <ac:link><ri:page ri:content-title="Week One" /></ac:link>.</p>"#,
    );
    mock.seed_page(
        "1003",
        "Week One",
        Some("1002"),
        "<p>План работ, день за днём.</p>",
    );
    mock.seed_page(
        "1004",
        "Policies",
        Some("1001"),
        r#"<p>New here? Read <ac:link><ri:page ri:content-title="Onboarding" /></ac:link>.</p>"#,
    );
    mock.seed_comment("1002", "<p>Is this current?</p>", CommentKind::Footer);
    mock.attach_directly("1003", "plan.txt", b"day one: badge");
}

fn seed_eng(mock: &MockClient) {
    mock.seed_space("ENG", "Engineering", "global", None);
    mock.seed_page_in(
        "ENG",
        "2001",
        "Engineering Home",
        None,
        "<p>Engineering.</p>",
    );
    mock.set_homepage("ENG", "2001");
    mock.seed_page_in(
        "ENG",
        "2002",
        "Runbooks",
        Some("2001"),
        r#"<p>New starters: <ac:link><ri:page ri:space-key="DOCS" ri:content-title="Week One" /></ac:link>.</p>"#,
    );
}

pub(crate) fn move_request(root: &str, target: &str) -> MoveRequest {
    MoveRequest {
        roots: vec![root.into()],
        source: SpaceRef {
            key: "DOCS".into(),
            dir: "DOCS".into(),
            numeric: Some("1001".into()),
        },
        dest: SpaceRef {
            key: "ENG".into(),
            dir: "ENG".into(),
            numeric: Some("2001".into()),
        },
        position: MovePosition::Append,
        target_id: target.into(),
        new_parent_id: Some(target.into()),
        new_title: None,
        on_conflict: OnConflict::Fail,
        rewrite_links: true,
        relativize: false,
        message: Some("move onboarding to engineering".into()),
        wait_secs: 5,
    }
}

pub(crate) async fn links_of(
    mock: &MockClient,
    page_id: &str,
) -> Result<Vec<(String, String, bool)>> {
    let space = mock.page_space(page_id).ok_or("no such page")?;
    let body = mock.page_body(page_id).ok_or("no such page")?;
    let moves = HashMap::new();
    let ctx = crossmove::LinkContext {
        space_before: &space,
        space_after: &space,
        moves: &moves,
        relativize: false,
        exists: None,
    };
    let mut out = Vec::new();
    for link in crossmove::link_targets(&body, &ctx) {
        let (space, title) = link.reaches;
        let found = mock.find_page_by_title(&space, &title).await?.is_some();
        out.push((space, title, found));
    }
    Ok(out)
}
