use crate::checker::Raw;
use crate::failure::{Failure, Result};
use crate::site::{run_json, Site};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub const PREFIX: &str = "CFT";
pub const SCALE_KEY: &str = "CFTSCALE";

pub struct TestSpace {
    pub key: String,
    pub site: Site,
}

impl TestSpace {
    pub fn create(site: &Site, dir: &Path) -> Result<Self> {
        let key = format!("{PREFIX}{}", unique_number());
        run_json(
            site,
            dir,
            &[
                "space",
                "create",
                &key,
                "--name",
                &format!("confed live test {key}"),
                "--description",
                "Made by the confed test suite; deleted when the test ends.",
                "-y",
            ],
        )?;
        Ok(Self {
            key,
            site: site.clone(),
        })
    }

    pub fn clone_into(&self, dir: &Path, name: &str) -> Result<PathBuf> {
        let store = ["--credential-store", "sqlite"];
        run_json(
            &self.site,
            dir,
            &[&["clone", self.key.as_str(), name][..], &store].concat(),
        )?;
        Ok(dir.join(name))
    }
}

impl Drop for TestSpace {
    fn drop(&mut self) {
        let (site, key) = (self.site.clone(), self.key.clone());
        let deleted = delete_now(move || async move {
            let raw = Raw::new(&site)?;
            Ok(raw.delete(&format!("rest/api/space/{key}")).await?.0)
        });
        match deleted {
            Ok(status) if status < 300 || status == 404 => {}
            other => eprintln!(
                "could not delete space {}: {other:?}; `make live-sweep`",
                self.key
            ),
        }
    }
}

pub fn delete_now<F, D>(delete: F) -> Result<u16>
where
    F: FnOnce() -> D + Send + 'static,
    D: Future<Output = Result<u16>>,
{
    // Drop cannot await, nor start a runtime inside the test's, so a thread does (ADR-0021#d175)
    let done = std::thread::spawn(move || {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?
            .block_on(delete())
    })
    .join();
    done.unwrap_or_else(|_| Err(Failure::new("the deletion panicked")))
}

pub fn unique_number() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        % 100_000_000
}
