//! Argument resolution with strict precedence:
//!
//! 1. CLI flag
//! 2. environment (`CONFED_*`)
//! 3. stored config (from `init`, in `.state.db`/`.session.db`)
//! 4. interactive prompt — only when stdin is a TTY and neither
//!    `--non-interactive` nor `--json` was given
//!
//! A non-interactive run fails at step 4 (exit 2) instead of asking. Every resolved
//! value remembers where it came from, for `config --list` and `doctor`.

use crate::error::{ConfedError, Result};
use std::collections::BTreeMap;

/// Where a resolved value came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// Given on the command line.
    Flag,
    /// Read from a `CONFED_*` environment variable.
    Env,
    /// Saved by `init` or `config --set`.
    Stored,
    /// Typed by the user when asked.
    Prompt,
    /// Built in: nothing else set it.
    Default,
}

impl Source {
    /// The lowercase name `config --list` and `doctor` print.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Source::Flag => "flag",
            Source::Env => "env",
            Source::Stored => "stored",
            Source::Prompt => "prompt",
            Source::Default => "default",
        }
    }
}

/// A value together with where it came from.
#[derive(Clone, Debug, PartialEq)]
pub struct Resolved<T> {
    /// The value to use.
    pub value: T,
    /// The step of the precedence that gave it.
    pub source: Source,
}

impl<T> Resolved<T> {
    /// Pair a value with its source.
    pub fn new(value: T, source: Source) -> Self {
        Self { value, source }
    }
}

/// Describes one configurable value: how to name it in errors and where to look.
#[derive(Clone, Copy, Debug)]
pub struct ValueSpec {
    /// Human name used in messages, e.g. "space key".
    pub name: &'static str,
    /// The CLI flag, `--space`; empty when there is none.
    pub flag: &'static str,
    /// The environment variable, `CONFED_SPACE`; empty when there is none.
    pub env: &'static str,
    /// Key in the stored config.
    pub key: &'static str,
    /// Secrets are never echoed and are masked in `config --list`.
    pub secret: bool,
}

/// Where the Confluence server is, without a page path.
pub const BASE_URL: ValueSpec = ValueSpec {
    name: "Confluence base URL",
    flag: "--base-url",
    env: "CONFED_BASE_URL",
    key: "base_url",
    secret: false,
};
/// The API token or personal access token to sign in with.
pub const TOKEN: ValueSpec = ValueSpec {
    name: "API token",
    flag: "--token",
    env: "CONFED_TOKEN",
    key: "token",
    secret: true,
};
/// Who signs in: an email on Cloud, a username on Data Center.
pub const USERNAME: ValueSpec = ValueSpec {
    name: "username or email",
    flag: "--user",
    env: "CONFED_USERNAME",
    key: "username",
    secret: false,
};
/// The key of the space the workspace mirrors.
pub const SPACE: ValueSpec = ValueSpec {
    name: "space key",
    flag: "--space",
    env: "CONFED_SPACE",
    key: "space",
    secret: false,
};
/// Which Confluence this is: Cloud or Data Center.
pub const FLAVOR: ValueSpec = ValueSpec {
    name: "Confluence flavor",
    flag: "--flavor",
    env: "CONFED_FLAVOR",
    key: "flavor",
    secret: false,
};
/// How many requests may run at once.
pub const CONCURRENCY: ValueSpec = ValueSpec {
    name: "request concurrency",
    flag: "--concurrency",
    env: "CONFED_CONCURRENCY",
    key: "concurrency",
    secret: false,
};
/// Requests a second, at most; `0` for no limit. Cloud defaults to about five.
pub const RATE: ValueSpec = ValueSpec {
    name: "requests a second (0: no limit)",
    flag: "--rate",
    env: "CONFED_RATE",
    key: "rate",
    secret: false,
};
/// The command that opens a page for editing.
pub const EDITOR: ValueSpec = ValueSpec {
    name: "editor",
    flag: "--editor",
    env: "CONFED_EDITOR",
    key: "editor",
    secret: false,
};

/// How much of the inline comments a page body shows.
pub const COMMENT_MARKS: ValueSpec = ValueSpec {
    name: "inline comment marks in page bodies (full, ids, off)",
    flag: "--comment-marks",
    env: "CONFED_COMMENT_MARKS",
    key: "comments.marks",
    secret: false,
};

/// The page whose content is copied to the top of `CLAUDE.md` and `AGENTS.md`.
///
/// Only the workspace stores it: there is no flag and no environment variable.
pub const RULES_PAGE: ValueSpec = ValueSpec {
    name: "page holding this space's rules for agents",
    flag: "",
    env: "",
    key: "rules_page_id",
    secret: false,
};

/// The page whose subtree is all this workspace syncs (`clone --root`).
/// Only the workspace stores it, like [`RULES_PAGE`].
pub const SCOPE_ROOT: ValueSpec = ValueSpec {
    name: "page whose subtree this workspace syncs",
    flag: "",
    env: "",
    key: "scope_root",
    secret: false,
};

/// The label a page must carry for this workspace to sync it
/// (`clone --label`).
pub const SCOPE_LABEL: ValueSpec = ValueSpec {
    name: "label of the pages this workspace syncs",
    flag: "",
    env: "",
    key: "scope_label",
    secret: false,
};

/// Every value `confed config --set` accepts.
pub const SETTABLE: &[ValueSpec] = &[
    SPACE,
    CONCURRENCY,
    RATE,
    EDITOR,
    BASE_URL,
    FLAVOR,
    COMMENT_MARKS,
    RULES_PAGE,
    SCOPE_ROOT,
    SCOPE_LABEL,
];

/// Asks the user for a value. The CLI supplies a TTY implementation; tests and
/// non-interactive runs supply [`NoPrompt`].
pub trait Prompter: Send + Sync {
    /// Ask for the value `spec` describes; `Ok(None)` when prompting is not possible.
    ///
    /// # Errors
    ///
    /// Fails when the terminal cannot be read or the user cancels.
    fn prompt(&self, spec: &ValueSpec) -> Result<Option<String>>;
}

/// Prompting disabled: `--non-interactive`, `--json`, or no TTY.
pub struct NoPrompt;

impl Prompter for NoPrompt {
    fn prompt(&self, _spec: &ValueSpec) -> Result<Option<String>> {
        Ok(None)
    }
}

/// Scripted answers, for tests.
pub struct ScriptedPrompt(pub BTreeMap<&'static str, String>);

impl Prompter for ScriptedPrompt {
    fn prompt(&self, spec: &ValueSpec) -> Result<Option<String>> {
        Ok(self.0.get(spec.key).cloned())
    }
}

/// Resolves values by precedence: flag, environment, stored config, prompt.
pub struct ConfigResolver {
    env: BTreeMap<String, String>,
    stored: BTreeMap<String, String>,
    prompter: Box<dyn Prompter>,
    interactive: bool,
}

impl ConfigResolver {
    /// Read the environment from the process.
    #[must_use]
    pub fn from_env(interactive: bool, prompter: Box<dyn Prompter>) -> Self {
        let env = std::env::vars()
            .filter(|(k, _)| k.starts_with("CONFED_"))
            .collect::<BTreeMap<_, _>>();
        Self {
            env,
            stored: BTreeMap::new(),
            prompter,
            interactive,
        }
    }

    /// Explicit environment, for tests.
    #[must_use]
    pub fn with_env(
        env: BTreeMap<String, String>,
        interactive: bool,
        prompter: Box<dyn Prompter>,
    ) -> Self {
        Self {
            env,
            stored: BTreeMap::new(),
            prompter,
            interactive,
        }
    }

    /// Add the config the workspace saved: the third step of the precedence.
    #[must_use]
    pub fn with_stored(mut self, stored: BTreeMap<String, String>) -> Self {
        self.stored = stored;
        self
    }

    /// Set one stored value, as [`Self::with_stored`] does for all of them.
    pub fn set_stored(&mut self, key: &str, value: impl Into<String>) {
        self.stored.insert(key.to_string(), value.into());
    }

    /// Whether [`Self::require`] may ask the user.
    #[must_use]
    pub fn is_interactive(&self) -> bool {
        self.interactive
    }

    /// Look through flag → env → stored, without prompting.
    #[must_use]
    pub fn lookup(&self, spec: &ValueSpec, flag: Option<&str>) -> Option<Resolved<String>> {
        if let Some(v) = flag.filter(|v| !v.is_empty()) {
            return Some(Resolved::new(v.to_string(), Source::Flag));
        }
        if let Some(v) = self.env.get(spec.env).filter(|v| !v.is_empty()) {
            return Some(Resolved::new(v.clone(), Source::Env));
        }
        if let Some(v) = self.stored.get(spec.key).filter(|v| !v.is_empty()) {
            return Some(Resolved::new(v.clone(), Source::Stored));
        }
        None
    }

    /// The value, asking for it when the run is interactive.
    ///
    /// # Errors
    ///
    /// Fails with [`ConfedError::Usage`] when no step of the precedence gives a value,
    /// and with the prompter's error when asking fails.
    pub fn require(&self, spec: &ValueSpec, flag: Option<&str>) -> Result<Resolved<String>> {
        if let Some(found) = self.lookup(spec, flag) {
            return Ok(found);
        }
        if self.interactive {
            if let Some(answer) = self.prompter.prompt(spec)? {
                if !answer.is_empty() {
                    return Ok(Resolved::new(answer, Source::Prompt));
                }
            }
        }
        Err(ConfedError::missing_value(spec.name, spec.flag, spec.env))
    }

    /// Like [`Self::require`], but falls back to a default instead of failing.
    pub fn or_default(
        &self,
        spec: &ValueSpec,
        flag: Option<&str>,
        default: impl Into<String>,
    ) -> Resolved<String> {
        self.lookup(spec, flag)
            .unwrap_or_else(|| Resolved::new(default.into(), Source::Default))
    }

    /// Every value confed knows about, with its source — powers `config --list`.
    #[must_use]
    pub fn describe(&self, specs: &[ValueSpec]) -> Vec<(ValueSpec, Option<Resolved<String>>)> {
        specs
            .iter()
            .map(|spec| {
                let resolved = self.lookup(spec, None).map(|mut r| {
                    if spec.secret {
                        r.value = "***".to_string();
                    }
                    r
                });
                (*spec, resolved)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    fn stored(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn flag_beats_env_beats_stored_beats_prompt() {
        let prompt: BTreeMap<&'static str, String> =
            [("space", "FROM_PROMPT".to_string())].into_iter().collect();
        let resolver = ConfigResolver::with_env(
            env(&[("CONFED_SPACE", "FROM_ENV")]),
            true,
            Box::new(ScriptedPrompt(prompt)),
        )
        .with_stored(stored(&[("space", "FROM_STORED")]));

        let r = resolver.require(&SPACE, Some("FROM_FLAG")).unwrap();
        assert_eq!((r.value.as_str(), r.source), ("FROM_FLAG", Source::Flag));

        let r = resolver.require(&SPACE, None).unwrap();
        assert_eq!((r.value.as_str(), r.source), ("FROM_ENV", Source::Env));

        let resolver = ConfigResolver::with_env(
            env(&[]),
            true,
            Box::new(ScriptedPrompt(
                [("space", "FROM_PROMPT".to_string())].into_iter().collect(),
            )),
        )
        .with_stored(stored(&[("space", "FROM_STORED")]));
        let r = resolver.require(&SPACE, None).unwrap();
        assert_eq!(
            (r.value.as_str(), r.source),
            ("FROM_STORED", Source::Stored)
        );

        let resolver = ConfigResolver::with_env(
            env(&[]),
            true,
            Box::new(ScriptedPrompt(
                [("space", "FROM_PROMPT".to_string())].into_iter().collect(),
            )),
        );
        let r = resolver.require(&SPACE, None).unwrap();
        assert_eq!(
            (r.value.as_str(), r.source),
            ("FROM_PROMPT", Source::Prompt)
        );
    }

    #[test]
    fn non_interactive_fails_fast_instead_of_prompting() {
        let resolver = ConfigResolver::with_env(env(&[]), false, Box::new(NoPrompt));
        let err = resolver.require(&SPACE, None).unwrap_err();
        assert_eq!(err.exit_code(), crate::error::ExitCode::Usage);
        let hint = err.hint().unwrap();
        assert!(hint.contains("--space"), "{hint}");
        assert!(hint.contains("CONFED_SPACE"), "{hint}");
        assert!(hint.contains("confed init"), "{hint}");
    }

    #[test]
    fn interactive_but_unanswered_still_fails_rather_than_hanging() {
        let resolver = ConfigResolver::with_env(env(&[]), true, Box::new(NoPrompt));
        assert_eq!(
            resolver.require(&SPACE, None).unwrap_err().exit_code(),
            crate::error::ExitCode::Usage
        );
    }

    #[test]
    fn empty_values_are_treated_as_absent() {
        let resolver =
            ConfigResolver::with_env(env(&[("CONFED_SPACE", "")]), false, Box::new(NoPrompt))
                .with_stored(stored(&[("space", "DOCS")]));
        let r = resolver.require(&SPACE, Some("")).unwrap();
        assert_eq!((r.value.as_str(), r.source), ("DOCS", Source::Stored));
    }

    #[test]
    fn defaults_are_reported_as_such() {
        let resolver = ConfigResolver::with_env(env(&[]), false, Box::new(NoPrompt));
        let r = resolver.or_default(&CONCURRENCY, None, "4");
        assert_eq!((r.value.as_str(), r.source), ("4", Source::Default));
    }

    #[test]
    fn describe_masks_secrets_but_shows_sources() {
        let resolver = ConfigResolver::with_env(
            env(&[("CONFED_TOKEN", "super-secret"), ("CONFED_SPACE", "DOCS")]),
            false,
            Box::new(NoPrompt),
        );
        let described = resolver.describe(&[TOKEN, SPACE]);

        let token = described[0].1.as_ref().unwrap();
        assert_eq!(token.value, "***");
        assert_eq!(token.source, Source::Env);

        let space = described[1].1.as_ref().unwrap();
        assert_eq!(space.value, "DOCS");
    }

    #[test]
    fn unrelated_environment_variables_are_ignored() {
        let resolver =
            ConfigResolver::with_env(env(&[("SPACE", "WRONG")]), false, Box::new(NoPrompt));
        assert!(resolver.lookup(&SPACE, None).is_none());
    }
}
