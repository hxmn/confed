//! `.session.db` — how confed remembers who you are.
//!
//! The token goes to the OS keyring when there is one, and the file then only says
//! where. Without a keyring the token is in the file itself, which is private to its
//! owner and refused when it is not.
//!
//! Reading or writing a secret blocks until the platform's keyring answers, which may
//! ask the user.

use crate::error::{ConfedError, Result};
use confed_api::{Auth, Flavor, Secret};
use rusqlite::{params, Connection, OptionalExtension};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

/// The credential database's file name, in the workspace root.
pub const SESSION_DB_FILENAME: &str = ".session.db";
/// The file name of the credential an instance root keeps for its workspaces. A member
/// without a [`SESSION_DB_FILENAME`] of its own uses it.
pub const INSTANCE_SESSION_DB_FILENAME: &str = ".confed-instance-session.db";
const KEYRING_SERVICE: &str = "confed";

const SCHEMA: &str = r"
CREATE TABLE IF NOT EXISTS session (
  id               INTEGER PRIMARY KEY CHECK (id = 1),
  base_url         TEXT NOT NULL,
  flavor           TEXT NOT NULL CHECK (flavor IN ('cloud','datacenter')),
  auth_method      TEXT NOT NULL CHECK (auth_method IN ('api_token','pat','basic')),
  username         TEXT,
  secret_backend   TEXT NOT NULL CHECK (secret_backend IN ('keyring','sqlite')),
  secret_value     TEXT,
  created_at       TEXT NOT NULL,
  last_verified_at TEXT
);
";

/// How a request proves who is asking.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuthMethod {
    /// Cloud: email + API token (HTTP Basic).
    ApiToken,
    /// Data Center: Personal Access Token (Bearer).
    Pat,
    /// Username + password (HTTP Basic).
    Basic,
}

impl AuthMethod {
    /// The word the database and `--json` use: `api_token`, `pat` or `basic`.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            AuthMethod::ApiToken => "api_token",
            AuthMethod::Pat => "pat",
            AuthMethod::Basic => "basic",
        }
    }

    /// Read back what [`Self::as_str`] wrote.
    ///
    /// # Errors
    ///
    /// Fails when `s` is none of the three words.
    pub fn parse(s: &str) -> Result<Self> {
        match s {
            "api_token" => Ok(AuthMethod::ApiToken),
            "pat" => Ok(AuthMethod::Pat),
            "basic" => Ok(AuthMethod::Basic),
            other => Err(ConfedError::Other(format!("unknown auth method `{other}`"))),
        }
    }

    /// What a flavor uses by default when the user does not say.
    #[must_use]
    pub fn default_for(flavor: Flavor) -> Self {
        match flavor {
            Flavor::Cloud => AuthMethod::ApiToken,
            Flavor::DataCenter => AuthMethod::Pat,
        }
    }
}

/// Where a secret is kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SecretBackend {
    /// The keyring of the operating system.
    Keyring,
    /// The credential database itself.
    Sqlite,
}

impl SecretBackend {
    /// The word the database uses: `keyring` or `sqlite`.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            SecretBackend::Keyring => "keyring",
            SecretBackend::Sqlite => "sqlite",
        }
    }
}

/// Who a workspace signs in as, without the secret.
#[derive(Clone, Debug)]
pub struct Session {
    /// The server's URL.
    pub base_url: String,
    /// Which Confluence the server is.
    pub flavor: Flavor,
    /// How the secret is sent.
    pub auth_method: AuthMethod,
    /// The email or username; `None` for a personal access token.
    pub username: Option<String>,
    /// Where the secret is.
    pub secret_backend: SecretBackend,
    /// When the credential was first stored, as an ISO 8601 timestamp.
    pub created_at: String,
    /// When the server last accepted it, as an ISO 8601 timestamp.
    pub last_verified_at: Option<String>,
}

impl Session {
    /// Build the HTTP auth for this session, given the resolved secret.
    #[must_use]
    pub fn auth_with(&self, secret: Secret) -> Auth {
        match self.auth_method {
            AuthMethod::Pat => Auth::Bearer(secret),
            AuthMethod::ApiToken | AuthMethod::Basic => Auth::Basic {
                user: self.username.clone().unwrap_or_default(),
                secret,
            },
        }
    }
}

/// An open credential database, holding one session at most.
#[derive(Debug)]
pub struct SessionStore {
    conn: Connection,
    path: PathBuf,
}

impl SessionStore {
    /// Open the workspace's own credential database, creating it when it is not there.
    ///
    /// # Errors
    ///
    /// Fails when the file cannot be created or opened, or when other users can read
    /// it.
    pub fn open(dir: &Path) -> Result<Self> {
        Self::open_file(&dir.join(SESSION_DB_FILENAME))
    }

    /// The instance root's shared credential, `.confed-instance-session.db`.
    ///
    /// # Errors
    ///
    /// Fails when the file cannot be created or opened, or when other users can read
    /// it.
    pub fn open_instance(root: &Path) -> Result<Self> {
        Self::open_file(&root.join(INSTANCE_SESSION_DB_FILENAME))
    }

    /// Whether the instance root has a shared credential.
    #[must_use]
    pub fn instance_exists(root: &Path) -> bool {
        root.join(INSTANCE_SESSION_DB_FILENAME).exists()
    }

    /// Open (or create, `0600`) the credential database at `path`.
    ///
    /// # Errors
    ///
    /// Fails when the file cannot be created or opened, or when other users can read
    /// it.
    pub fn open_file(path: &Path) -> Result<Self> {
        let path = path.to_path_buf();
        let existed = path.exists();
        if existed {
            check_permissions(&path)?;
        } else {
            create_private(&path)?;
        }
        let conn = Connection::open(&path)
            .map_err(|e| ConfedError::failed(format!("could not open {}", path.display()), e))?;
        conn.execute_batch(SCHEMA)?;
        // a token with no user is not under the default entry (ADR-0021#d66)
        let has_account = conn
            .prepare("SELECT 1 FROM pragma_table_info('session') WHERE name = 'keyring_account'")?
            .exists([])?;
        if !has_account {
            conn.execute_batch("ALTER TABLE session ADD COLUMN keyring_account TEXT")?;
        }
        if !existed {
            restrict_permissions(&path)?;
        }
        Ok(Self { conn, path })
    }

    /// Whether the workspace has a credential database of its own.
    #[must_use]
    pub fn exists(dir: &Path) -> bool {
        dir.join(SESSION_DB_FILENAME).exists()
    }

    /// Where the database is.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The stored session, `None` when nobody has signed in.
    ///
    /// # Errors
    ///
    /// Fails when the database cannot be read, or holds a word this build does not
    /// know.
    pub fn load(&self) -> Result<Option<Session>> {
        self.conn
            .query_row(
                "SELECT base_url, flavor, auth_method, username, secret_backend,
                        created_at, last_verified_at
                 FROM session WHERE id = 1",
                [],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, Option<String>>(3)?,
                        r.get::<_, String>(4)?,
                        r.get::<_, String>(5)?,
                        r.get::<_, Option<String>>(6)?,
                    ))
                },
            )
            .optional()?
            .map(
                |(base_url, flavor, method, username, backend, created, verified)| {
                    Ok::<_, ConfedError>(Session {
                        base_url,
                        flavor: flavor.parse().map_err(ConfedError::Other)?,
                        auth_method: AuthMethod::parse(&method)?,
                        username,
                        secret_backend: if backend == "keyring" {
                            SecretBackend::Keyring
                        } else {
                            SecretBackend::Sqlite
                        },
                        created_at: created,
                        last_verified_at: verified,
                    })
                },
            )
            .transpose()
    }

    /// Persist credentials, preferring the OS keyring.
    ///
    /// `force_backend` is the choice made with `--credential-store`. Without one, a
    /// keyring that does not work means the database. Returns the backend that was
    /// used.
    ///
    /// # Errors
    ///
    /// Fails when the keyring was asked for and does not work, or when the database
    /// cannot be written.
    pub fn save(
        &self,
        session: &Session,
        secret: &Secret,
        force_backend: Option<SecretBackend>,
    ) -> Result<SecretBackend> {
        let account = account_for_new(session, secret);
        let backend = match force_backend {
            Some(SecretBackend::Sqlite) => SecretBackend::Sqlite,
            Some(SecretBackend::Keyring) => {
                keyring_set(&account, secret).map_err(|e| {
                    ConfedError::failed(
                        "--credential-store keyring was requested but the keyring is unavailable",
                        e,
                    )
                })?;
                SecretBackend::Keyring
            }
            None => match keyring_set(&account, secret) {
                Ok(()) => SecretBackend::Keyring,
                Err(e) => {
                    tracing::debug!(target: "confed::session", error = %e, "keyring unavailable, storing in .session.db");
                    SecretBackend::Sqlite
                }
            },
        };

        let stored_secret = match backend {
            SecretBackend::Keyring => None,
            SecretBackend::Sqlite => Some(secret.expose().to_string()),
        };

        self.conn.execute(
            "INSERT INTO session
                (id, base_url, flavor, auth_method, username, secret_backend, secret_value,
                 created_at, last_verified_at, keyring_account)
             VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
             ON CONFLICT(id) DO UPDATE SET
                base_url = excluded.base_url, flavor = excluded.flavor,
                auth_method = excluded.auth_method, username = excluded.username,
                secret_backend = excluded.secret_backend, secret_value = excluded.secret_value,
                last_verified_at = excluded.last_verified_at,
                keyring_account = excluded.keyring_account",
            params![
                session.base_url,
                session.flavor.as_str(),
                session.auth_method.as_str(),
                session.username,
                backend.as_str(),
                stored_secret,
                session.created_at,
                session.last_verified_at,
                (backend == SecretBackend::Keyring).then_some(account.as_str()),
            ],
        )?;
        restrict_permissions(&self.path)?;
        Ok(backend)
    }

    /// Move the stored credential to another backend.
    ///
    /// The old copy is removed. `fallback_secret` is used when the stored one cannot be
    /// read. Reading or writing the keyring may ask the user.
    ///
    /// # Errors
    ///
    /// Fails when there is no secret to move, or the target backend cannot store it.
    pub fn switch_backend(
        &self,
        session: &Session,
        target: SecretBackend,
        fallback_secret: Option<Secret>,
    ) -> Result<Session> {
        if session.secret_backend == target {
            return Ok(session.clone());
        }

        let secret = match self.load_secret(session) {
            Ok(Some(secret)) => secret,
            other => fallback_secret.ok_or_else(|| {
                ConfedError::Auth(format!(
                    "the stored credential could not be read ({}), so there is nothing to move;                      pass --token or set CONFED_TOKEN to supply it",
                    match other {
                        Err(e) => e.full_message(),
                        _ => "nothing was stored".to_string(),
                    }
                ))
            })?,
        };

        let mut moved = session.clone();
        moved.secret_backend = target;
        let actual = self.save(&moved, &secret, Some(target))?;
        moved.secret_backend = actual;

        match (session.secret_backend, actual) {
            (SecretBackend::Keyring, SecretBackend::Sqlite) => {
                let account = self.account_of(session)?;
                let _ = keyring_delete(&account);
            }
            (SecretBackend::Sqlite, SecretBackend::Keyring) => {
                self.conn
                    .execute("UPDATE session SET secret_value = NULL WHERE id = 1", [])?;
            }
            _ => {}
        }
        Ok(moved)
    }

    /// The stored secret, `None` when nothing is stored.
    ///
    /// # Errors
    ///
    /// Fails when the keyring does not give it, or the database cannot be read.
    pub fn load_secret(&self, session: &Session) -> Result<Option<Secret>> {
        match session.secret_backend {
            SecretBackend::Sqlite => Ok(self
                .conn
                .query_row("SELECT secret_value FROM session WHERE id = 1", [], |r| {
                    r.get::<_, Option<String>>(0)
                })
                .optional()?
                .flatten()
                .map(Secret::new)),
            SecretBackend::Keyring => {
                let account = self.account_of(session)?;
                match keyring_get(&account) {
                    Ok(secret) => Ok(Some(secret)),
                    Err(e) => Err(ConfedError::Auth(format!(
                        "credentials are stored in the OS keyring but could not be read ({e}); \
                         set CONFED_TOKEN or re-run `confed init`"
                    ))),
                }
            }
        }
    }

    /// Record that the server accepted the credential just now.
    ///
    /// # Errors
    ///
    /// Fails when the database cannot be written.
    pub fn mark_verified(&self) -> Result<()> {
        self.conn.execute(
            "UPDATE session SET last_verified_at = ?1 WHERE id = 1",
            params![crate::state::now()],
        )?;
        Ok(())
    }

    fn account_of(&self, session: &Session) -> Result<String> {
        let recorded: Option<String> = self
            .conn
            .query_row(
                "SELECT keyring_account FROM session WHERE id = 1",
                [],
                |r| r.get(0),
            )
            .optional()?
            .flatten();
        Ok(recorded
            .unwrap_or_else(|| keyring_account(&session.base_url, session.username.as_deref())))
    }

    /// Forget the stored credential, in the keyring and in the database.
    ///
    /// # Errors
    ///
    /// Fails when the database cannot be written. A keyring that does not answer is not
    /// an error.
    pub fn clear(&self, session: &Session) -> Result<()> {
        if session.secret_backend == SecretBackend::Keyring {
            let account = self.account_of(session)?;
            let _ = keyring_delete(&account);
        }
        self.conn.execute("DELETE FROM session WHERE id = 1", [])?;
        Ok(())
    }
}

/// Whether two sessions keep their secret under the same keyring entry, so
/// that clearing one would take the other's secret with it.
#[must_use]
pub fn same_keyring_entry(a: &Session, b: &Session) -> bool {
    a.secret_backend == SecretBackend::Keyring
        && b.secret_backend == SecretBackend::Keyring
        && keyring_account(&a.base_url, a.username.as_deref())
            == keyring_account(&b.base_url, b.username.as_deref())
}

// without a user, two tokens for one server must not share an entry (ADR-0021#d66)
fn account_for_new(session: &Session, secret: &Secret) -> String {
    if session.username.is_some() {
        return keyring_account(&session.base_url, session.username.as_deref());
    }
    let mut print = crate::state::hex(&Sha256::digest(secret.expose().as_bytes()));
    print.truncate(12);
    format!("{}|token:{print}", session.base_url)
}

fn keyring_account(base_url: &str, username: Option<&str>) -> String {
    format!("{base_url}|{}", username.unwrap_or(""))
}

// a keyring backend panics on a thread that runs an async runtime (SPEC-0005#s13)
fn off_runtime<T, F>(call: F) -> std::result::Result<T, keyring::Error>
where
    T: Send + 'static,
    F: FnOnce() -> std::result::Result<T, keyring::Error> + Send + 'static,
{
    match std::thread::spawn(call).join() {
        Ok(result) => result,
        Err(_) => Err(keyring::Error::PlatformFailure(Box::new(
            std::io::Error::other("the platform keyring panicked"),
        ))),
    }
}

fn keyring_set(account: &str, secret: &Secret) -> std::result::Result<(), keyring::Error> {
    // the thread's copy is a `Secret` too, so it is wiped when dropped (ADR-0021#d77)
    let (account, secret) = (account.to_string(), Secret::new(secret.expose()));
    off_runtime(move || {
        keyring::Entry::new(KEYRING_SERVICE, &account)?.set_password(secret.expose())
    })
}

fn keyring_get(account: &str) -> std::result::Result<Secret, keyring::Error> {
    let account = account.to_string();
    let password =
        off_runtime(move || keyring::Entry::new(KEYRING_SERVICE, &account)?.get_password())?;
    Ok(Secret::new(password))
}

fn keyring_delete(account: &str) -> std::result::Result<(), keyring::Error> {
    let account = account.to_string();
    off_runtime(move || keyring::Entry::new(KEYRING_SERVICE, &account)?.delete_credential())
}

/// Whether a keyring that works is present.
#[must_use]
pub fn keyring_available() -> bool {
    let probe = keyring_account("confed://probe", Some("probe"));
    !matches!(
        off_runtime(move || keyring::Entry::new(KEYRING_SERVICE, &probe)?.get_password()),
        Err(keyring::Error::PlatformFailure(_)
            | keyring::Error::Invalid(_, _)
            | keyring::Error::NoDefaultStore)
    )
}

// private from its first instant, before SQLite writes a token to it (ADR-0021#d67)
fn create_private(path: &Path) -> Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    match options.open(path) {
        Ok(_) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => check_permissions(path),
        Err(e) => Err(ConfedError::io(format!("creating {}", path.display()), e)),
    }
}

#[cfg(unix)]
pub(crate) fn restrict_permissions(path: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let perms = std::fs::Permissions::from_mode(0o600);
    std::fs::set_permissions(path, perms)
        .map_err(|e| ConfedError::io(format!("setting 0600 on {}", path.display()), e))
}

#[cfg(not(unix))]
pub(crate) fn restrict_permissions(_path: &Path) -> Result<()> {
    Ok(())
}

#[cfg(unix)]
fn check_permissions(path: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::metadata(path)
        .map_err(|e| ConfedError::io(format!("reading {}", path.display()), e))?
        .permissions()
        .mode()
        & 0o777;
    if mode & 0o077 != 0 {
        return Err(ConfedError::state_with_hint(
            format!(
                "{} is readable by other users (mode {:o})",
                path.display(),
                mode
            ),
            format!("run `chmod 600 {}`", path.display()),
        ));
    }
    Ok(())
}

#[cfg(not(unix))]
fn check_permissions(_path: &Path) -> Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_tokens_on_one_server_keep_two_keyring_entries() {
        let mut session = sample(SecretBackend::Keyring);
        session.username = None;
        let a = account_for_new(&session, &Secret::new("token-a"));
        let b = account_for_new(&session, &Secret::new("token-b"));
        assert_ne!(a, b, "a second init must not replace the first's token");
        assert_eq!(
            a,
            account_for_new(&session, &Secret::new("token-a")),
            "one token, one entry"
        );
        assert!(
            !a.contains("token-a"),
            "the entry's name does not give the token away: {a}"
        );
        session.username = Some("alice.ng".into());
        assert_eq!(
            account_for_new(&session, &Secret::new("x")),
            format!("{}|alice.ng", session.base_url)
        );
    }

    #[test]
    fn a_store_from_before_the_entry_was_recorded_still_opens() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(SESSION_DB_FILENAME);
        create_private(&path).unwrap();
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(SCHEMA).unwrap();
        drop(conn);
        let store = SessionStore::open_file(&path).unwrap();
        let session = sample(SecretBackend::Keyring);
        assert_eq!(
            store.account_of(&session).unwrap(),
            keyring_account(&session.base_url, session.username.as_deref())
        );
    }

    #[cfg(unix)]
    #[test]
    fn the_credential_file_is_private_from_the_moment_it_exists() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(SESSION_DB_FILENAME);
        create_private(&path).unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "{mode:o}");
        let store = SessionStore::open_file(&path).unwrap();
        let mode = std::fs::metadata(store.path())
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600, "{mode:o}");
    }

    fn sample(backend: SecretBackend) -> Session {
        Session {
            base_url: "https://wiki.example.com".into(),
            flavor: Flavor::DataCenter,
            auth_method: AuthMethod::Pat,
            username: None,
            secret_backend: backend,
            created_at: crate::state::now(),
            last_verified_at: None,
        }
    }

    #[test]
    fn sqlite_fallback_round_trips_the_secret() {
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::open(dir.path()).unwrap();
        let mut session = sample(SecretBackend::Sqlite);

        let backend = store
            .save(
                &session,
                &Secret::new("pat-123"),
                Some(SecretBackend::Sqlite),
            )
            .unwrap();
        assert_eq!(backend, SecretBackend::Sqlite);
        session.secret_backend = backend;

        let loaded = store.load().unwrap().unwrap();
        assert_eq!(loaded.base_url, "https://wiki.example.com");
        assert_eq!(loaded.flavor, Flavor::DataCenter);
        assert_eq!(loaded.auth_method, AuthMethod::Pat);
        assert_eq!(
            store.load_secret(&session).unwrap().unwrap().expose(),
            "pat-123"
        );
    }

    #[test]
    #[cfg(unix)]
    fn the_session_file_is_created_private() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::open(dir.path()).unwrap();
        store
            .save(
                &sample(SecretBackend::Sqlite),
                &Secret::new("x"),
                Some(SecretBackend::Sqlite),
            )
            .unwrap();
        let mode = std::fs::metadata(store.path())
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600, "found mode {mode:o}");
    }

    #[test]
    #[cfg(unix)]
    fn a_world_readable_session_file_is_refused() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        {
            let _ = SessionStore::open(dir.path()).unwrap();
        }
        let path = dir.path().join(SESSION_DB_FILENAME);
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();

        let err = SessionStore::open(dir.path()).unwrap_err();
        assert_eq!(err.exit_code(), crate::error::ExitCode::State);
        assert!(err.hint().unwrap().contains("chmod 600"));
    }

    #[test]
    fn auth_shape_follows_the_method() {
        let pat = sample(SecretBackend::Sqlite).auth_with(Secret::new("tok"));
        assert!(matches!(pat, Auth::Bearer(_)));

        let mut cloud = sample(SecretBackend::Sqlite);
        cloud.auth_method = AuthMethod::ApiToken;
        cloud.username = Some("me@example.com".into());
        match cloud.auth_with(Secret::new("tok")) {
            Auth::Basic { user, .. } => assert_eq!(user, "me@example.com"),
            other => panic!("expected basic auth, got {other:?}"),
        }
    }

    #[test]
    fn default_auth_method_per_flavor() {
        assert_eq!(AuthMethod::default_for(Flavor::Cloud), AuthMethod::ApiToken);
        assert_eq!(AuthMethod::default_for(Flavor::DataCenter), AuthMethod::Pat);
    }

    #[test]
    fn clearing_removes_the_row() {
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::open(dir.path()).unwrap();
        let session = sample(SecretBackend::Sqlite);
        store
            .save(&session, &Secret::new("x"), Some(SecretBackend::Sqlite))
            .unwrap();
        store.clear(&session).unwrap();
        assert!(store.load().unwrap().is_none());
    }
    fn store(dir: &std::path::Path) -> (SessionStore, Session) {
        let store = SessionStore::open(dir).unwrap();
        let session = Session {
            base_url: "https://wiki.example.com".into(),
            flavor: Flavor::DataCenter,
            auth_method: AuthMethod::Pat,
            username: None,
            secret_backend: SecretBackend::Sqlite,
            created_at: crate::state::now(),
            last_verified_at: None,
        };
        store
            .save(
                &session,
                &Secret::new("pat-123"),
                Some(SecretBackend::Sqlite),
            )
            .unwrap();
        (store, session)
    }

    #[test]
    fn switching_to_the_backend_already_in_use_is_a_no_op() {
        let dir = tempfile::tempdir().unwrap();
        let (store, session) = store(dir.path());

        let moved = store
            .switch_backend(&session, SecretBackend::Sqlite, None)
            .unwrap();
        assert_eq!(moved.secret_backend, SecretBackend::Sqlite);
        assert_eq!(
            store.load_secret(&moved).unwrap().unwrap().expose(),
            "pat-123"
        );
    }

    #[test]
    fn a_credential_that_cannot_be_read_can_still_be_supplied() {
        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::open(dir.path()).unwrap();
        let session = Session {
            base_url: "https://wiki.example.com".into(),
            flavor: Flavor::DataCenter,
            auth_method: AuthMethod::Pat,
            username: Some("nobody-has-this-account".into()),
            secret_backend: SecretBackend::Keyring,
            created_at: crate::state::now(),
            last_verified_at: None,
        };

        let err = store
            .switch_backend(&session, SecretBackend::Sqlite, None)
            .unwrap_err();
        assert_eq!(err.exit_code(), crate::error::ExitCode::Auth);
        assert!(
            err.to_string().contains("CONFED_TOKEN"),
            "the message says how to fix it"
        );

        let moved = store
            .switch_backend(
                &session,
                SecretBackend::Sqlite,
                Some(Secret::new("supplied")),
            )
            .unwrap();
        assert_eq!(moved.secret_backend, SecretBackend::Sqlite);
        assert_eq!(
            store.load_secret(&moved).unwrap().unwrap().expose(),
            "supplied"
        );
    }

    #[test]
    fn moving_to_sqlite_makes_the_secret_readable_without_a_keyring() {
        let dir = tempfile::tempdir().unwrap();
        let (store, mut session) = store(dir.path());
        session.secret_backend = SecretBackend::Keyring;

        let moved = store
            .switch_backend(
                &session,
                SecretBackend::Sqlite,
                Some(Secret::new("pat-123")),
            )
            .unwrap();
        assert_eq!(moved.secret_backend, SecretBackend::Sqlite);
        assert_eq!(
            store.load().unwrap().unwrap().secret_backend,
            SecretBackend::Sqlite
        );
        assert_eq!(
            store.load_secret(&moved).unwrap().unwrap().expose(),
            "pat-123"
        );
    }
    #[tokio::test]
    async fn keyring_calls_are_safe_from_inside_the_async_runtime() {
        let _ = keyring_available();

        let dir = tempfile::tempdir().unwrap();
        let store = SessionStore::open(dir.path()).unwrap();
        let session = Session {
            base_url: "https://wiki.example.com".into(),
            flavor: Flavor::DataCenter,
            auth_method: AuthMethod::Pat,
            username: Some("confed-test".into()),
            secret_backend: SecretBackend::Sqlite,
            created_at: crate::state::now(),
            last_verified_at: None,
        };

        let backend = store.save(&session, &Secret::new("token"), None).unwrap();
        let mut stored = session;
        stored.secret_backend = backend;
        assert_eq!(
            store.load_secret(&stored).unwrap().unwrap().expose(),
            "token"
        );

        store.clear(&stored).unwrap();
    }
}
