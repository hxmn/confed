//! The end-to-end tests of `confed-core`, one module per scenario in `docs/scenarios`.

mod scenario_0002_sync_on_both_flavors;
mod scenario_0010_moves_between_spaces;
mod scenario_0011_generated_edits;
mod scenario_0012_interrupted_sync;
mod scenario_0013_large_space;

type TestResult<T = ()> = Result<T, Box<dyn std::error::Error + Send + Sync>>;
