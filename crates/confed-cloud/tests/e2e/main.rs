//! The end-to-end tests of `confed-cloud`, one module per scenario in `docs/scenarios`.

mod scenario_0001_live_cloud;
mod scenario_0005_cloud_client;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error + Send + Sync>>;
