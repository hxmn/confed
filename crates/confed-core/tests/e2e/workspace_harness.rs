use confed_api::{ConfluenceClient, Flavor, MockClient, SpaceId};
use confed_core::sync::{
    FetchOptions, FetchOutcome, PullOptions, PullOutcome, PushOptions, PushOutcome, SyncEngine,
    COMMENTS_CHECKED_AT_KEY,
};
use confed_core::workspace::Workspace;
use confed_core::worktree::{self, PageStanding, PageState};
use std::path::PathBuf;
use std::sync::Arc;

pub(crate) type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;

pub(crate) const COMMENTED: &str = "<p>Read this during your <ac:inline-comment-marker ac:ref=\"marker-1\">first week checklist</ac:inline-comment-marker> and then ask questions.</p>";

pub(crate) struct Harness {
    _dir: tempfile::TempDir,
    pub(crate) ws: Workspace,
    pub(crate) mock: Arc<MockClient>,
    pub(crate) engine: SyncEngine,
}

impl Harness {
    pub(crate) fn new(flavor: Flavor) -> Result<Self> {
        let dir = tempfile::tempdir()?;
        let ws = Workspace::create(dir.path())?;
        ws.state().set_meta("space_key", "DOCS")?;
        ws.state().set_meta("base_url", "https://mock.test")?;
        ws.state().set_meta("flavor", flavor.as_str())?;

        let mock = Arc::new(MockClient::new(flavor));
        let engine = SyncEngine::new(
            mock.clone() as Arc<dyn ConfluenceClient>,
            SpaceId {
                key: "DOCS".into(),
                numeric: Some("1001".into()),
            },
            2,
        );
        Ok(Self {
            _dir: dir,
            ws,
            mock,
            engine,
        })
    }

    pub(crate) fn path(&self, relative: &str) -> PathBuf {
        self.ws.root().join(relative)
    }

    pub(crate) fn read(&self, relative: &str) -> Result<String> {
        std::fs::read_to_string(self.path(relative))
            .map_err(|e| format!("reading {relative}: {e}").into())
    }

    pub(crate) fn write(&self, relative: &str, content: &str) -> Result {
        Ok(std::fs::write(self.path(relative), content)?)
    }

    pub(crate) fn edit_body(&self, relative: &str, addition: &str) -> Result {
        let mut content = self.read(relative)?;
        if !content.ends_with('\n') {
            content.push('\n');
        }
        content.push_str(addition);
        self.write(relative, &content)
    }

    fn page_status(&self, page_id: &str) -> Result<PageStanding> {
        worktree::scan(&self.ws)?
            .find(page_id)
            .cloned()
            .ok_or_else(|| format!("no status for page {page_id}").into())
    }

    pub(crate) fn comment_drafts(&self, page_id: &str) -> Result<usize> {
        Ok(self.page_status(page_id)?.comment_drafts)
    }

    pub(crate) fn status(&self, page_id: &str) -> Result<PageState> {
        Ok(self.page_status(page_id)?.state)
    }

    pub(crate) async fn fetch(&mut self) -> Result<FetchOutcome> {
        Ok(self
            .engine
            .fetch(&mut self.ws, &FetchOptions::default())
            .await?)
    }

    pub(crate) async fn pull(&mut self) -> Result<PullOutcome> {
        pull_with(self, PullOptions::everything()).await
    }

    pub(crate) async fn push(&mut self) -> Result<PushOutcome> {
        let opts = PushOptions {
            with_comments: true,
            ..Default::default()
        };
        Ok(self.engine.push(&mut self.ws, &opts).await?)
    }
}

macro_rules! both_flavors {
    ($name:ident, $body:expr) => {
        #[tokio::test]
        async fn $name() {
            for flavor in [confed_api::Flavor::Cloud, confed_api::Flavor::DataCenter] {
                let test: fn($crate::workspace_harness::Harness) -> _ = $body;
                test($crate::workspace_harness::Harness::new(flavor).unwrap()).await;
            }
        }
    };
}
pub(crate) use both_flavors;

pub(crate) async fn pull_with(h: &mut Harness, opts: PullOptions) -> Result<PullOutcome> {
    Ok(h.engine.pull(&mut h.ws, &opts).await?)
}

pub(crate) async fn pull_page(h: &mut Harness, page: &str) -> Result<PullOutcome> {
    let opts = PullOptions {
        scope: vec![page.to_string()],
        ..PullOptions::everything()
    };
    pull_with(h, opts).await
}

pub(crate) fn push_attachments() -> PushOptions {
    PushOptions {
        with_attachments: true,
        ..Default::default()
    }
}

pub(crate) fn comment_reads(h: &Harness, page_id: &str) -> usize {
    count(&h.mock.comment_listings(), page_id)
}

pub(crate) fn attachment_reads(h: &Harness, page_id: &str) -> usize {
    count(&h.mock.attachment_listings(), page_id)
}

fn count(listings: &[String], page_id: &str) -> usize {
    listings.iter().filter(|p| *p == page_id).count()
}

pub(crate) fn comment_updates(outcome: &PullOutcome) -> Result<Vec<&str>> {
    let pages = outcome.updated.iter().filter(|p| p.ops == ["comments"]);
    pages
        .map(|p| {
            if p.from_version == p.to_version {
                Ok(p.page_id.as_str())
            } else {
                Err(format!("the page itself changed: {p:?}").into())
            }
        })
        .collect()
}

pub(crate) fn updates(outcome: &PullOutcome) -> Vec<(&str, Vec<&str>)> {
    outcome
        .updated
        .iter()
        .map(|p| {
            (
                p.page_id.as_str(),
                p.ops.iter().map(String::as_str).collect(),
            )
        })
        .collect()
}

pub(crate) fn listed_files(h: &Harness, page_file: &str) -> Result<Vec<String>> {
    let file = confed_core::frontmatter::parse(&h.read(page_file)?, page_file)?;
    let managed = file.frontmatter.managed.ok_or("no managed block")?;
    Ok(managed.attachments.into_iter().map(|a| a.file).collect())
}

pub(crate) fn last_checked_minutes_ago(h: &Harness, minutes: i64) -> Result {
    let then = chrono::Utc::now() - chrono::Duration::minutes(minutes);
    let mark = then.to_rfc3339_opts(chrono::SecondsFormat::Secs, true);
    Ok(h.ws.state().set_meta(COMMENTS_CHECKED_AT_KEY, &mark)?)
}
