//! Errors and the exit-code contract. Agents script against these numbers, so
//! the mapping is part of the public interface and is covered by tests.

use confed_api::error::is_certificate_error;
pub use confed_api::error::with_causes;
use confed_api::{ApiError, SpaceRefusal};
use std::path::PathBuf;
use thiserror::Error;

/// What a space key may be, on both flavors: said by every refusal of one.
pub const SPACE_KEY_RULE: &str =
    "a space key is 1 to 255 characters, uppercase letters A-Z and digits 0-9 only (DOCS, ENG2)";

/// The result of an operation in confed.
pub type Result<T> = std::result::Result<T, ConfedError>;

const NOT_INITIALIZED: &str = "this directory is not a confed workspace (.state.db not found)";

/// Process exit codes. Documented in docs/commands.md ("Exit codes").
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum ExitCode {
    /// It worked.
    Ok = 0,
    /// A failure none of the other codes describes.
    Error = 1,
    /// The arguments are wrong, or a required value is missing.
    Usage = 2,
    /// The server did not accept the credential.
    Auth = 3,
    /// Both sides changed, or a merge conflict is unresolved.
    Conflict = 4,
    /// The server could not be reached.
    Network = 5,
    /// There is no such page, space or file.
    NotFound = 6,
    /// The workspace is not in a state that allows it.
    State = 7,
    /// Some of the work was done and some failed.
    Partial = 8,
    /// This kind of Confluence cannot do it.
    Unsupported = 9,
    /// `--exit-code` and differences exist. Deliberately outside the error range.
    Differences = 10,
    /// Stopped by Ctrl-C (SIGINT) between pages; 128 + the signal number, as
    /// shells report it.
    Interrupted = 130,
}

impl ExitCode {
    /// The number, as `std::process::exit` takes it.
    #[must_use]
    pub fn as_i32(self) -> i32 {
        i32::from(self.as_u8())
    }

    /// The number as a process reports it.
    #[must_use]
    pub fn as_u8(self) -> u8 {
        self as u8
    }

    /// The name used in the JSON output, such as `NOT_FOUND`.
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

/// Why an operation failed. The variant decides the exit code (ADR-0013#d278).
#[derive(Debug, Error)]
pub enum ConfedError {
    /// Bad or missing arguments, including a required value that could not be
    /// resolved in non-interactive mode.
    #[error("{message}")]
    Usage {
        /// What is wrong with the arguments.
        message: String,
        /// What to do about it.
        hint: Option<String>,
    },

    /// The server did not accept the credential.
    #[error("authentication failed: {0}")]
    Auth(String),

    /// Version conflict or unresolved merge conflict.
    #[error("{0}")]
    Conflict(String),

    /// The server could not be reached.
    #[error("network error: {message}")]
    Network {
        /// What went wrong.
        message: String,
        /// The error from the HTTP client, when there is one.
        #[source]
        source: Option<Box<dyn std::error::Error + Send + Sync>>,
    },

    /// There is no such page, space or file.
    #[error("not found: {0}")]
    NotFound(String),

    /// A local precondition failed: not initialized, dirty files in the way,
    /// tampered frontmatter, lock held, corrupt preserved block.
    #[error("{message}")]
    State {
        /// What is in the way.
        message: String,
        /// What to do about it.
        hint: Option<String>,
    },

    /// Some operations succeeded and some failed.
    #[error("{0}")]
    Partial(String),

    /// This kind of Confluence cannot do it.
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
        /// The name of the refusal, such as `key_taken`.
        kind: &'static str,
        /// The exit code it ends the process with.
        exit: ExitCode,
        /// What was refused, for a person.
        message: String,
        /// What to do about it.
        hint: Option<String>,
    },

    /// A failure none of the other variants describes.
    #[error("{0}")]
    Other(String),

    /// A database file could not be opened.
    #[error("could not open {}", path.display())]
    OpenDatabase {
        /// The database file.
        path: PathBuf,
        /// The error from SQLite.
        #[source]
        source: rusqlite::Error,
    },

    /// A state database could not be read or written.
    #[error("the state database failed")]
    Sqlite(#[from] rusqlite::Error),

    /// A file could not be read or written.
    #[error("{context}")]
    Io {
        /// What was being done.
        context: String,
        /// The error from the operating system.
        #[source]
        source: std::io::Error,
    },

    /// A page could not be converted.
    #[error("conversion failed")]
    Convert(#[from] confed_converter::ConvertError),

    /// The frontmatter of a page is not valid YAML.
    #[error("could not parse YAML frontmatter")]
    Yaml(#[from] serde_norway::Error),

    /// A value could not be read or written as JSON.
    #[error("could not read or write JSON")]
    Json(#[from] serde_json::Error),

    /// The server's answer is not what the endpoint promises.
    #[error("unexpected response from {context}")]
    Response {
        /// What was being read.
        context: String,
        /// The error from the JSON parser.
        #[source]
        source: serde_json::Error,
    },
}

impl ConfedError {
    /// The exit code this error ends the process with.
    #[must_use]
    pub fn exit_code(&self) -> ExitCode {
        match self {
            ConfedError::Usage { .. } => ExitCode::Usage,
            ConfedError::Auth(_) => ExitCode::Auth,
            ConfedError::Conflict(_) => ExitCode::Conflict,
            ConfedError::Network { .. } => ExitCode::Network,
            ConfedError::NotFound(_) => ExitCode::NotFound,
            ConfedError::State { .. } => ExitCode::State,
            ConfedError::Partial(_) => ExitCode::Partial,
            ConfedError::Unsupported(_) => ExitCode::Unsupported,
            ConfedError::Interrupted(_) => ExitCode::Interrupted,
            ConfedError::Refused { exit, .. } => *exit,
            ConfedError::Other(_)
            | ConfedError::OpenDatabase { .. }
            | ConfedError::Sqlite(_)
            | ConfedError::Io { .. }
            | ConfedError::Convert(_)
            | ConfedError::Yaml(_)
            | ConfedError::Json(_)
            | ConfedError::Response { .. } => ExitCode::Error,
        }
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
            ConfedError::Network { .. } if is_certificate_error(&with_causes(self)) => Some(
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

    /// A [`ConfedError::Refused`] with its name and exit code.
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

    /// A [`ConfedError::Usage`] without a hint.
    pub fn usage(message: impl Into<String>) -> Self {
        ConfedError::Usage {
            message: message.into(),
            hint: None,
        }
    }

    /// A [`ConfedError::Usage`] that says what to do.
    pub fn usage_with_hint(message: impl Into<String>, hint: impl Into<String>) -> Self {
        ConfedError::Usage {
            message: message.into(),
            hint: Some(hint.into()),
        }
    }

    /// A [`ConfedError::State`] without a hint.
    pub fn state(message: impl Into<String>) -> Self {
        ConfedError::State {
            message: message.into(),
            hint: None,
        }
    }

    /// A [`ConfedError::State`] that says what to do.
    pub fn state_with_hint(message: impl Into<String>, hint: impl Into<String>) -> Self {
        ConfedError::State {
            message: message.into(),
            hint: Some(hint.into()),
        }
    }

    /// A [`ConfedError::Network`] with nothing beneath it to keep.
    pub fn network(message: impl Into<String>) -> Self {
        ConfedError::Network {
            message: message.into(),
            source: None,
        }
    }

    /// A [`ConfedError::Io`] that says what was being done.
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

    /// The error for a directory that is not in a workspace.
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
            // A refusal is a permission; `confed init` cannot help (ADR-0013#d166)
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
            ApiError::Network { message, source } => ConfedError::Network { message, source },
            ApiError::RateLimited(m) => ConfedError::network(m),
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
            ApiError::Decode { context, source } => ConfedError::Response { context, source },
            ApiError::Url(m) => ConfedError::Usage {
                message: m,
                hint: None,
            },
            ApiError::Io(e) => ConfedError::Io {
                context: "reading or writing a transferred file".into(),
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
            (ConfedError::network("x"), ExitCode::Network),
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
}
