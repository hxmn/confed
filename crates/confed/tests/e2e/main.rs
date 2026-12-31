//! The end-to-end tests of `confed`, one module per scenario in `docs/scenarios`.

mod env;
mod live;
mod schema;

mod scenario_0001_live_cloud;
mod scenario_0003_cli_with_mock_server;
mod scenario_0008_administration;
mod scenario_0009_instance_of_several_spaces;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error + Send + Sync>>;
