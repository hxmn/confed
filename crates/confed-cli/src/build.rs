//! What this binary was built from: recorded by the crate's build script.

use std::sync::LazyLock;

/// The commit, as its first seven digits; `unknown` outside confed's repository
/// and its published packages.
pub const COMMIT: &str = env!("CONFED_COMMIT");

/// The compiler, as `rustc --version` names it.
pub const RUSTC: &str = env!("CONFED_RUSTC");

/// When it was built, in ISO 8601.
#[must_use]
pub fn built() -> String {
    env!("CONFED_BUILT")
        .parse()
        .ok()
        .and_then(|seconds| chrono::DateTime::from_timestamp(seconds, 0))
        .map_or_else(
            || "unknown".to_string(),
            |time| time.format("%Y-%m-%dT%H:%M:%SZ").to_string(),
        )
}

/// What `confed --version` prints after the program's name.
pub static VERSION_TEXT: LazyLock<String> = LazyLock::new(|| {
    format!(
        "{}\ncommit:  {COMMIT}\nbuilt:   {}\nrustc:   {RUSTC}",
        env!("CARGO_PKG_VERSION"),
        built()
    )
});
