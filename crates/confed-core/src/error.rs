//! Errors and the exit-code contract. Agents script against these numbers, so
//! the mapping is part of the public interface and is covered by tests.

use confed_api::error::with_causes;
use confed_api::{ApiError, SpaceRefusal};
use thiserror::Error;

/// What a space key may be, on both flavors: said by every refusal of one.
pub const SPACE_KEY_RULE: &str =
    "a space key is 1 to 255 characters, uppercase letters A-Z and digits 0-9 only (DOCS, ENG2)";

/// `std::result::Result` with [`ConfedError`] as the error, used across the crate.
pub type Result<T> = std::result::Result<T, ConfedError>;

const NOT_INITIALIZED: &str = "this directory is not a confed workspace (.state.db not found)";

/// Process exit codes. Documented in docs/commands.md ("Exit codes").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub enum ExitCode {
    /// 0: the command did what was asked.
    Ok = 0,
    /// 1: a failure no other code describes.
    Error = 1,
    /// 2: bad or missing arguments, or a value a non-interactive run could not resolve.
    Usage = 2,
    /// 3: the server rejected the credentials.
    Auth = 3,
    /// 4: a version conflict, or an unresolved merge conflict.
    Conflict = 4,
    /// 5: connectivity, TLS, a timeout, or rate limiting that survived the retries.
    Network = 5,
    /// 6: no such page, space, attachment or comment.
    NotFound = 6,
    /// 7: a local precondition failed, or the server refused a permission.
    State = 7,
    /// 8: some operations succeeded and some failed.
    Partial = 8,
    /// 9: the operation does not exist on this Confluence flavor or release.
    Unsupported = 9,
    /// 10: `--exit-code` was given and differences exist. Not an error.
    Differences = 10,
    /// 130: stopped by Ctrl-C between pages.
    Interrupted = 130,
}

impl ExitCode {
    /// The number the process exits with.
    #[must_use]
    pub fn as_i32(self) -> i32 {
        self as i32
    }

    /// The stable name of the code, as `--json` prints it (`NOT_FOUND`).
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            ExitCode::Ok => "OK",
            ExitCode::Error => "ERROR",
            ExitCode::Usage => "USAGE",
            ExitCode::Auth => "AUTH",
            ExitCode::Conflict => "CONFLICT",
            ExitCode::Network => "NETWORK",
            ExitCode::NotFound => "NOT_FOUND",
            ExitCode::State => "STATE",
            ExitCode::Partial => "PARTIAL",
            ExitCode::Unsupported => "UNSUPPORTED",
            ExitCode::Differences => "DIFFERENCES",
            ExitCode::Interrupted => "INTERRUPTED",
        }
    }
}

/// Everything that can go wrong in confed, sorted by the exit code it leads to.
#[derive(Debug, Error)]
pub enum ConfedError {
    /// Bad or missing arguments, including a required value that could not be
    /// resolved in non-interactive mode.
    #[error("{message}")]
    Usage {
        /// What is wrong, as shown to the user.
        message: String,
        /// The next step to suggest, when there is one.
        hint: Option<String>,
    },

    /// The server rejected the credentials. Carries what it said.
    #[error("authentication failed: {0}")]
    Auth(String),

    /// Version conflict or unresolved merge conflict.
    #[error("{0}")]
    Conflict(String),

    /// The server could not be reached or kept refusing for rate. Carries the cause.
    #[error("network error: {0}")]
    Network(String),

    /// Carries what was looked for: a page, space, attachment or comment.
    #[error("not found: {0}")]
    NotFound(String),

    /// A local precondition failed: not initialized, dirty files in the way,
    /// tampered frontmatter, lock held, corrupt preserved block.
    #[error("{message}")]
    State {
        /// What is wrong, as shown to the user.
        message: String,
        /// The next step to suggest, when there is one.
        hint: Option<String>,
    },

    /// Some operations succeeded and some failed.
    #[error("{0}")]
    Partial(String),

    /// The operation does not exist on this Confluence. Carries the whole message.
    #[error("{0}")]
    Unsupported(String),

    /// Ctrl-C, honoured between pages: everything finished is recorded, the
    /// rest is left for the next run.
    #[error("{0}")]
    Interrupted(String),

    /// A refusal confed names, for `errors[].kind` in `--json`: a space key
    /// that is taken, a missing permission. Its exit code is one of the above.
    #[error("{message}")]
    Refused {
        /// The stable name of the refusal, such as `key_taken` or `no_permission`.
        kind: &'static str,
        /// The exit code this refusal leads to.
        exit: ExitCode,
        /// What was refused, as shown to the user.
        message: String,
        /// The next step to suggest, when there is one.
        hint: Option<String>,
    },

    /// A failure none of the other variants describes. Carries the whole message.
    #[error("{0}")]
    Other(String),

    /// `.state.db`, `.pages.db` or `.session.db` could not be read or written.
    #[error("database error")]
    Sqlite(#[from] rusqlite::Error),

    /// A file system or other I/O operation failed.
    #[error("{context}")]
    Io {
        /// What was being done, such as `reading Onboarding.md`.
        context: String,
        /// The error the operating system gave.
        #[source]
        source: std::io::Error,
    },

    /// A page could not be converted between storage format and Markdown.
    #[error("conversion failed")]
    Convert(#[from] confed_converter::ConvertError),

    /// A page file's frontmatter is not valid YAML, or could not be written as YAML.
    #[error("could not parse YAML frontmatter")]
    Yaml(#[from] serde_norway::Error),

    /// JSON confed stores or prints could not be read or written.
    #[error(transparent)]
    Json(#[from] serde_json::Error),

    /// A failure with a cause that none of the other variants describes.
    #[error("{context}")]
    Failed {
        /// What could not be done, such as `could not open .state.db`.
        context: String,
        /// Why it could not.
        #[source]
        source: Box<dyn std::error::Error + Send + Sync>,
    },
}

impl ConfedError {
    /// The exit code a process that fails with this error ends with.
    #[must_use]
    pub fn exit_code(&self) -> ExitCode {
        match self {
            ConfedError::Usage { .. } => ExitCode::Usage,
            ConfedError::Auth(_) => ExitCode::Auth,
            ConfedError::Conflict(_) => ExitCode::Conflict,
            ConfedError::Network(_) => ExitCode::Network,
            ConfedError::NotFound(_) => ExitCode::NotFound,
            ConfedError::State { .. } => ExitCode::State,
            ConfedError::Partial(_) => ExitCode::Partial,
            ConfedError::Unsupported(_) => ExitCode::Unsupported,
            ConfedError::Interrupted(_) => ExitCode::Interrupted,
            ConfedError::Refused { exit, .. } => *exit,
            ConfedError::Other(_)
            | ConfedError::Sqlite(_)
            | ConfedError::Io { .. }
            | ConfedError::Convert(_)
            | ConfedError::Yaml(_)
            | ConfedError::Json(_)
            | ConfedError::Failed { .. } => ExitCode::Error,
        }
    }

    /// The message followed by its causes, as the user is shown it.
    #[must_use]
    pub fn full_message(&self) -> String {
        with_causes(self)
    }

    /// Stable machine-readable code for `--json` output.
    #[must_use]
    pub fn code(&self) -> &'static str {
        self.exit_code().name()
    }

    /// The actionable next step, when there is one.
    #[must_use]
    pub fn hint(&self) -> Option<&str> {
        match self {
            ConfedError::Usage { hint, .. }
            | ConfedError::State { hint, .. }
            | ConfedError::Refused { hint, .. } => hint.as_deref(),
            ConfedError::Conflict(_) => Some("run `confed pull` to merge, then retry"),
            ConfedError::Auth(_) => {
                Some("run `confed init` to refresh credentials, or check CONFED_TOKEN")
            }
            ConfedError::Network(m) if confed_api::error::is_certificate_error(m) => Some(
                "the server's certificate is not signed by an authority this machine trusts; \
                 install your organisation's CA in the system certificate store, or point \
                 SSL_CERT_FILE at a PEM bundle that includes it",
            ),
            _ => None,
        }
    }

    /// The name of this refusal, when it has one (`key_taken`).
    #[must_use]
    pub fn kind(&self) -> Option<&'static str> {
        match self {
            ConfedError::Refused { kind, .. } => Some(kind),
            _ => None,
        }
    }

    /// A refusal with a stable `kind`, for callers that script against `--json`.
    pub fn refused(
        kind: &'static str,
        exit: ExitCode,
        message: impl Into<String>,
        hint: Option<String>,
    ) -> Self {
        ConfedError::Refused {
            kind,
            exit,
            message: message.into(),
            hint,
        }
    }

    /// [`Self::Failed`]: `context` says what could not be done, `source` why.
    pub fn failed(
        context: impl Into<String>,
        source: impl Into<Box<dyn std::error::Error + Send + Sync>>,
    ) -> Self {
        ConfedError::Failed {
            context: context.into(),
            source: source.into(),
        }
    }

    /// [`Self::Usage`] without a hint.
    pub fn usage(message: impl Into<String>) -> Self {
        ConfedError::Usage {
            message: message.into(),
            hint: None,
        }
    }

    /// [`Self::Usage`] with the next step to suggest.
    pub fn usage_with_hint(message: impl Into<String>, hint: impl Into<String>) -> Self {
        ConfedError::Usage {
            message: message.into(),
            hint: Some(hint.into()),
        }
    }

    /// [`Self::State`] without a hint.
    pub fn state(message: impl Into<String>) -> Self {
        ConfedError::State {
            message: message.into(),
            hint: None,
        }
    }

    /// [`Self::State`] with the next step to suggest.
    pub fn state_with_hint(message: impl Into<String>, hint: impl Into<String>) -> Self {
        ConfedError::State {
            message: message.into(),
            hint: Some(hint.into()),
        }
    }

    /// [`Self::Io`]; `context` says what was being done (`reading Onboarding.md`).
    pub fn io(context: impl Into<String>, source: std::io::Error) -> Self {
        ConfedError::Io {
            context: context.into(),
            source,
        }
    }

    /// A value that could not be resolved from flag, environment, or stored config.
    #[must_use]
    pub fn missing_value(what: &str, flag: &str, env: &str) -> Self {
        ConfedError::Usage {
            message: format!("missing {what}"),
            hint: Some(format!(
                "pass {flag}, set {env}, or run `confed init` in this directory \
                 (interactive prompts are disabled without a TTY)"
            )),
        }
    }

    /// No workspace here: `.state.db` was not found.
    #[must_use]
    pub fn not_initialized() -> Self {
        ConfedError::State {
            message: NOT_INITIALIZED.into(),
            hint: Some("run `confed init` or `confed clone <space>` first".into()),
        }
    }

    /// Whether this is [`Self::not_initialized`]: no workspace here at all,
    /// as opposed to one that is there and could not be opened.
    #[must_use]
    pub fn is_not_initialized(&self) -> bool {
        matches!(self, ConfedError::State { message, .. } if message == NOT_INITIALIZED)
    }
}

impl From<ApiError> for ConfedError {
    fn from(e: ApiError) -> Self {
        match e {
            ApiError::Auth(m) => ConfedError::Auth(m),
            // signed in but refused, so signing in again is no help (ADR-0021#d49)
            ApiError::Forbidden(m) => ConfedError::refused(
                "no_permission",
                ExitCode::State,
                m,
                Some(
                    "the credential works, but lacks the permission for this page or operation: \
                     ask a space administrator"
                        .into(),
                ),
            ),
            ApiError::Network {
                message,
                source: None,
            } => ConfedError::Network(message),
            ApiError::Network {
                message,
                source: Some(source),
            } => {
                let causes = with_causes(source.as_ref());
                ConfedError::Network(if message.is_empty() {
                    causes
                } else {
                    format!("{message}: {causes}")
                })
            }
            ApiError::RateLimited(m) => ConfedError::Network(m),
            ApiError::NotFound(m) => ConfedError::NotFound(m),
            ApiError::Conflict(m) => ConfedError::Conflict(m),
            ApiError::Unsupported { flavor, operation } => ConfedError::Unsupported(format!(
                "{operation} is not available on Confluence {flavor}"
            )),
            ApiError::Rejected(m) => ConfedError::State {
                message: m,
                hint: Some(
                    "the server checks the selection against its own copy of the page; \
                     run `confed pull`, then try again with the exact text it shows"
                        .into(),
                ),
            },
            ApiError::SpaceRefused { reason, message } => {
                let (exit, hint) = match reason {
                    SpaceRefusal::InvalidKey => (ExitCode::Usage, Some(SPACE_KEY_RULE.to_string())),
                    SpaceRefusal::KeyTaken => (
                        ExitCode::State,
                        Some("choose another key; archived and personal spaces keep theirs".into()),
                    ),
                    SpaceRefusal::NoPermission => (
                        ExitCode::State,
                        Some(
                            "ask a Confluence administrator for the permission to create spaces"
                                .into(),
                        ),
                    ),
                };
                ConfedError::Refused {
                    kind: reason.as_str(),
                    exit,
                    message,
                    hint,
                }
            }
            ApiError::Server { status, body } => {
                ConfedError::Other(format!("server returned {status}: {body}"))
            }
            ApiError::Decode { context, source } => {
                ConfedError::failed(format!("unexpected response from {context}"), source)
            }
            ApiError::Url(m) => ConfedError::Usage {
                message: m,
                hint: None,
            },
            ApiError::Io(e) => ConfedError::Io {
                context: "api".into(),
                source: e,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_403_is_a_permission_and_does_not_send_the_user_to_init() {
        let err = ConfedError::from(ApiError::Forbidden("GET content/1001: HTTP 403".into()));
        assert_eq!(err.kind(), Some("no_permission"));
        assert!(err.to_string().contains("1001"), "{err}");
        assert!(
            !err.hint().unwrap_or_default().contains("confed init"),
            "{err:?}"
        );
    }

    #[test]
    fn exit_codes_match_the_documented_table() {
        assert_eq!(ExitCode::Ok.as_i32(), 0);
        assert_eq!(ExitCode::Error.as_i32(), 1);
        assert_eq!(ExitCode::Usage.as_i32(), 2);
        assert_eq!(ExitCode::Auth.as_i32(), 3);
        assert_eq!(ExitCode::Conflict.as_i32(), 4);
        assert_eq!(ExitCode::Network.as_i32(), 5);
        assert_eq!(ExitCode::NotFound.as_i32(), 6);
        assert_eq!(ExitCode::State.as_i32(), 7);
        assert_eq!(ExitCode::Partial.as_i32(), 8);
        assert_eq!(ExitCode::Unsupported.as_i32(), 9);
        assert_eq!(ExitCode::Differences.as_i32(), 10);
    }

    #[test]
    fn every_error_variant_maps_to_its_code() {
        let cases: Vec<(ConfedError, ExitCode)> = vec![
            (ConfedError::usage("x"), ExitCode::Usage),
            (ConfedError::Auth("x".into()), ExitCode::Auth),
            (
                ConfedError::from(ApiError::Forbidden("page 1001: HTTP 403".into())),
                ExitCode::State,
            ),
            (ConfedError::Conflict("x".into()), ExitCode::Conflict),
            (ConfedError::Network("x".into()), ExitCode::Network),
            (ConfedError::NotFound("x".into()), ExitCode::NotFound),
            (ConfedError::state("x"), ExitCode::State),
            (ConfedError::Partial("x".into()), ExitCode::Partial),
            (ConfedError::Unsupported("x".into()), ExitCode::Unsupported),
            (ConfedError::Other("x".into()), ExitCode::Error),
        ];
        for (err, expected) in cases {
            assert_eq!(err.exit_code(), expected, "{err:?}");
        }
    }

    #[test]
    fn api_errors_carry_their_classification_across_the_boundary() {
        let err: ConfedError = ApiError::Conflict("stale".into()).into();
        assert_eq!(err.exit_code(), ExitCode::Conflict);
        let err: ConfedError =
            ApiError::unsupported(confed_api::Flavor::DataCenter, "resolve comment").into();
        assert_eq!(err.exit_code(), ExitCode::Unsupported);
        assert!(err.to_string().contains("datacenter"));
        let err: ConfedError = ApiError::RateLimited("429".into()).into();
        assert_eq!(err.exit_code(), ExitCode::Network);
    }

    #[test]
    fn missing_values_explain_all_three_resolution_paths() {
        let err = ConfedError::missing_value("space key", "--space", "CONFED_SPACE");
        let hint = err.hint().unwrap();
        assert!(hint.contains("--space"));
        assert!(hint.contains("CONFED_SPACE"));
        assert!(hint.contains("confed init"));
    }

    #[test]
    fn a_cause_is_told_once_and_only_by_the_full_message() {
        let missing = || std::io::Error::new(std::io::ErrorKind::NotFound, "no such file");
        for err in [
            ConfedError::io("reading Onboarding.md", missing()),
            ConfedError::failed("reading Onboarding.md", missing()),
        ] {
            assert_eq!(err.to_string(), "reading Onboarding.md");
            assert_eq!(err.full_message(), "reading Onboarding.md: no such file");
            assert_eq!(err.exit_code(), ExitCode::Error);
        }
        let err = ConfedError::from(ApiError::from(missing()));
        assert_eq!(err.full_message(), "api: no such file");
        let err = ConfedError::usage("missing space key");
        assert_eq!(err.full_message(), "missing space key");
    }
}
