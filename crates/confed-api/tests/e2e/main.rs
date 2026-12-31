//! The end-to-end tests of `confed-api`, one module per scenario in `docs/scenarios`.

mod scenario_0004_http_failures;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error + Send + Sync>>;
