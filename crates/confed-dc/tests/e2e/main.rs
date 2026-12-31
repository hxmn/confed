//! The end-to-end tests of `confed-dc`, one module per scenario in `docs/scenarios`.

mod scenario_0006_data_center_client;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error + Send + Sync>>;
