//! The end-to-end tests of `confed-converter`, one module per scenario in `docs/scenarios`.

mod corpus;

mod scenario_0007_conversion;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error + Send + Sync>>;
