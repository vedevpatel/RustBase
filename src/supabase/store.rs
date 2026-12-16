//! The local SQLite database: accounts, connection profiles and, in later
//! migrations, the metadata cache.
//!
//! It holds no secrets. Tokens and passwords live in the OS keychain
//! (see `credentials`).
//!
//! **Threads.** Calls are synchronous and share one connection behind a lock.
//! Opening the store and loading the workspace at startup, and single writes
//! for a user action (saving a project, adding or removing an account,
//! recording discovery after sign-in), run on the UI thread: each is about a
//! millisecond (PR #25 measured open 0.8 ms, load 0.03–0.12 ms). Anything
//! repeated or bulk runs on a background thread: warming the cache and
//! persisting a catalog read over a live connection. Keep new frequent work
//! off the UI thread, since a background write holds the same lock.

use std::fmt;
use std::fs::{self, OpenOptions};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, ErrorCode, Row, params};

use super::management::valid_ref;
use crate::postgres::Endpoint;

#[cfg(feature = "trace")]
static USES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Each entry upgrades the schema by one version. Never edit an entry that has
/// shipped; append a new one.
const MIGRATIONS: &[&str] = &[
    "
    CREATE TABLE accounts (
        id TEXT PRIMARY KEY,
        label TEXT NOT NULL,
        created_at INTEGER NOT NULL
    );
    CREATE TABLE profiles (
        id TEXT PRIMARY KEY,
        account_id TEXT REFERENCES accounts(id) ON DELETE CASCADE,
        project_ref TEXT,
        name TEXT NOT NULL,
        host TEXT NOT NULL,
        port INTEGER NOT NULL,
        database TEXT NOT NULL,
        db_user TEXT NOT NULL,
        ca_file TEXT,
        identity TEXT NOT NULL UNIQUE,
        created_at INTEGER NOT NULL
    );
    CREATE INDEX profiles_by_account ON profiles(account_id);
",
    // The metadata cache. Every row belongs to exactly one account or profile and
    // is deleted with it, so one project's metadata can never outlive or leak into
    // another's.
    "
    CREATE TABLE cached_discovery (
        owner_id TEXT PRIMARY KEY REFERENCES accounts(id) ON DELETE CASCADE,
        payload TEXT NOT NULL,
        version INTEGER NOT NULL,
        fetched_at INTEGER NOT NULL
    );
    CREATE TABLE cached_catalog (
        owner_id TEXT PRIMARY KEY REFERENCES profiles(id) ON DELETE CASCADE,
        payload TEXT NOT NULL,
        version INTEGER NOT NULL,
        fetched_at INTEGER NOT NULL
    );
",
];

#[derive(Debug)]
pub enum StoreError {
    Sqlite(rusqlite::Error),
    Io(std::io::Error),
    /// The file was written by a newer RustBase. It is left untouched.
    NewerSchema,
    Invalid(&'static str),
}

impl StoreError {
    fn is_corruption(&self) -> bool {
        matches!(
            self,
            Self::Sqlite(rusqlite::Error::SqliteFailure(error, _))
                if matches!(error.code, ErrorCode::NotADatabase | ErrorCode::DatabaseCorrupt)
        )
    }
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Sqlite(_) => f.write_str("The local database could not be used."),
            Self::Io(_) => f.write_str("The local data folder could not be used."),
            Self::NewerSchema => {
                f.write_str("The local database was created by a newer version of RustBase.")
            }
            Self::Invalid(message) => f.write_str(message),
        }
    }
}

/// The underlying SQLite or I/O error stays reachable for diagnostics; the
/// message shown to the user does not include it.
impl std::error::Error for StoreError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Sqlite(error) => Some(error),
            Self::Io(error) => Some(error),
            Self::NewerSchema | Self::Invalid(_) => None,
        }
    }
}

impl From<rusqlite::Error> for StoreError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Sqlite(error)
    }
}

impl From<std::io::Error> for StoreError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Account {
    pub id: String,
    pub label: String,
    pub created_at: i64,
}

/// How to reach one database. Holds no password.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Profile {
    pub id: String,
    /// The Supabase account whose token discovered this project. `None` for
    /// a manually entered or self-hosted database.
    pub account_id: Option<String>,
    pub project_ref: Option<String>,
    pub name: String,
    pub host: String,
    pub port: u16,
    pub database: String,
    pub user: String,
    pub ca_file: Option<PathBuf>,
}

impl Profile {
    pub fn new(
        account_id: Option<String>,
        project_ref: Option<String>,
        name: &str,
        endpoint: &Endpoint,
    ) -> Self {
        Self {
            id: random_id(),
            account_id,
            project_ref,
            name: name.trim().to_owned(),
            host: endpoint.host.clone(),
            port: endpoint.port,
            database: endpoint.database.clone(),
            user: endpoint.user.clone(),
            ca_file: endpoint.ca_file.clone(),
        }
    }

    pub fn endpoint(&self) -> Endpoint {
        Endpoint {
            host: self.host.clone(),
            port: self.port,
            database: self.database.clone(),
            user: self.user.clone(),
            ca_file: self.ca_file.clone(),
        }
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.name.is_empty() || self.name.chars().count() > 200 {
            return Err("Enter a name of up to 200 characters.".into());
        }
        if self.project_ref.as_deref().is_some_and(|r| !valid_ref(r)) {
            return Err("Invalid project reference.".into());
        }
        if self
            .ca_file
            .as_deref()
            .is_some_and(|path| path.to_str().is_none())
        {
            return Err("The CA certificate path must be valid text.".into());
        }
        self.endpoint().validate()
    }

    /// Two profiles with the same identity are the same connection.
    fn identity(&self) -> String {
        identity_of(
            self.account_id.as_deref(),
            self.project_ref.as_deref(),
            &self.host,
            self.port,
            &self.database,
            &self.user,
        )
    }
}

/// Marks identities written by `identity_of`. Older builds joined the fields
/// with `|`, which let a database or user name containing `|` collide with a
/// different connection.
const IDENTITY_PREFIX: &str = "v2;";

/// Every field is length-prefixed and an absent one is marked, so different
/// connections never share an identity whatever characters a database or user
/// name holds, and no account or project is confused with an empty one.
fn identity_of(
    account_id: Option<&str>,
    project_ref: Option<&str>,
    host: &str,
    port: u16,
    database: &str,
    user: &str,
) -> String {
    let mut identity = String::from(IDENTITY_PREFIX);
    for field in [
        account_id,
        project_ref,
        Some(host),
        Some(&port.to_string()),
        Some(database),
        Some(user),
    ] {
        match field {
            Some(text) => identity.push_str(&format!("{}:{text};", text.len())),
            None => identity.push_str("-;"),
        }
    }
    identity
}

/// Rewrites identities saved under an older scheme, so profiles saved before
/// the fix still dedupe and the unique index still holds. Each new identity is
/// unique among profiles whose connections differ, and never starts like an old
/// one, so no row can collide with another mid-way.
fn rehash_identities(conn: &mut Connection) -> Result<(), StoreError> {
    let transaction = conn.transaction()?;
    let rows = {
        let mut statement = transaction.prepare(
            "SELECT id, account_id, project_ref, host, port, database, db_user, identity
             FROM profiles WHERE identity NOT LIKE 'v2;%'",
        )?;
        statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    identity_of(
                        row.get::<_, Option<String>>(1)?.as_deref(),
                        row.get::<_, Option<String>>(2)?.as_deref(),
                        &row.get::<_, String>(3)?,
                        row.get::<_, u16>(4)?,
                        &row.get::<_, String>(5)?,
                        &row.get::<_, String>(6)?,
                    ),
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?
    };
    for (id, identity) in rows {
        transaction.execute(
            "UPDATE profiles SET identity = ?1 WHERE id = ?2",
            params![identity, id],
        )?;
    }
    Ok(transaction.commit()?)
}

pub struct Store {
    conn: Mutex<Connection>,
}

impl Store {
    /// Opens or creates the database at `path`, readable only by the owner.
    ///
    /// A file that is not a database is set aside as `<name>.corrupt-<time>`
    /// and replaced. It is never deleted, and a database from a newer version
    /// is never replaced.
    pub fn open(path: &Path) -> Result<Self, StoreError> {
        match Self::open_file(path) {
            Err(error) if error.is_corruption() => {
                let mut aside = path.as_os_str().to_owned();
                aside.push(format!(".corrupt-{}", now()));
                fs::rename(path, aside)?;
                Self::open_file(path)
            }
            other => other,
        }
    }

    pub fn open_in_memory() -> Result<Self, StoreError> {
        Self::init(Connection::open_in_memory()?)
    }

    fn open_file(path: &Path) -> Result<Self, StoreError> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
            restrict(parent, 0o700)?;
        }
        // Create the file ourselves so it never exists with wider permissions.
        let mut options = OpenOptions::new();
        options.create(true).append(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        drop(options.open(path)?);
        Self::init(Connection::open(path)?)
    }

    fn init(mut conn: Connection) -> Result<Self, StoreError> {
        conn.busy_timeout(std::time::Duration::from_secs(2))?;
        // `journal_mode` answers with a row, which `execute` would reject.
        // In-memory databases keep reporting "memory", which is fine.
        conn.query_row("PRAGMA journal_mode = WAL", [], |_| Ok(()))?;
        conn.execute_batch("PRAGMA foreign_keys = ON; PRAGMA synchronous = NORMAL;")?;
        migrate(&mut conn)?;
        rehash_identities(&mut conn)?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    /// How many times any store has used its database, for fixtures that
    /// check a step does not touch SQLite.
    #[cfg(feature = "trace")]
    pub fn uses() -> usize {
        USES.load(std::sync::atomic::Ordering::Relaxed)
    }

    #[cfg(test)]
    pub fn schema_version(&self) -> Result<i64, StoreError> {
        Ok(self
            .conn()
            .query_row("PRAGMA user_version", [], |row| row.get(0))?)
    }

    pub(super) fn conn(&self) -> std::sync::MutexGuard<'_, Connection> {
        #[cfg(feature = "trace")]
        USES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        // A panic while holding the lock leaves the database itself intact.
        self.conn
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn add_account(&self, label: &str) -> Result<Account, StoreError> {
        let label = label.trim();
        if label.is_empty() || label.chars().count() > 200 {
            return Err(StoreError::Invalid("Enter a name of up to 200 characters."));
        }
        let account = Account {
            id: random_id(),
            label: label.to_owned(),
            created_at: now(),
        };
        self.conn().execute(
            "INSERT INTO accounts (id, label, created_at) VALUES (?1, ?2, ?3)",
            params![account.id, account.label, account.created_at],
        )?;
        Ok(account)
    }

    pub fn accounts(&self) -> Result<Vec<Account>, StoreError> {
        let conn = self.conn();
        let mut statement =
            conn.prepare("SELECT id, label, created_at FROM accounts ORDER BY label, id")?;
        let rows = statement.query_map([], |row| {
            Ok(Account {
                id: row.get(0)?,
                label: row.get(1)?,
                created_at: row.get(2)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Removes the account and, by cascade, its profiles and cached metadata.
    /// The caller removes the token from the keychain.
    pub fn remove_account(&self, id: &str) -> Result<bool, StoreError> {
        Ok(self
            .conn()
            .execute("DELETE FROM accounts WHERE id = ?1", [id])?
            > 0)
    }

    /// Saves a profile. If one already exists for the same account, project,
    /// host, port, database and user it is renamed instead, and the stored
    /// profile (with its original id) is returned.
    pub fn save_profile(&self, profile: &Profile) -> Result<Profile, StoreError> {
        profile
            .validate()
            .map_err(|_| StoreError::Invalid("Invalid connection profile."))?;
        let conn = self.conn();
        conn.execute(
            "INSERT INTO profiles
                (id, account_id, project_ref, name, host, port, database, db_user, ca_file,
                 identity, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
             ON CONFLICT(identity) DO UPDATE SET name = excluded.name, ca_file = excluded.ca_file",
            params![
                profile.id,
                profile.account_id,
                profile.project_ref,
                profile.name,
                profile.host,
                profile.port,
                profile.database,
                profile.user,
                profile.ca_file.as_deref().and_then(Path::to_str),
                profile.identity(),
                now(),
            ],
        )?;
        let stored = conn.query_row(
            &format!("{PROFILE_SELECT} WHERE identity = ?1"),
            [profile.identity()],
            read_profile,
        )?;
        Ok(stored)
    }

    /// One profile by id. The app reads all profiles once at startup; only
    /// tests look one up.
    #[cfg(test)]
    pub fn profile(&self, id: &str) -> Result<Option<Profile>, StoreError> {
        use rusqlite::OptionalExtension as _;
        Ok(self
            .conn()
            .query_row(
                &format!("{PROFILE_SELECT} WHERE id = ?1"),
                [id],
                read_profile,
            )
            .optional()?)
    }

    pub fn profiles(&self) -> Result<Vec<Profile>, StoreError> {
        let conn = self.conn();
        let mut statement = conn.prepare(&format!("{PROFILE_SELECT} ORDER BY name, id"))?;
        let rows = statement.query_map([], read_profile)?;
        Ok(rows.collect::<Result<_, _>>()?)
    }
}

const PROFILE_SELECT: &str = "SELECT id, account_id, project_ref, name, host, port, database,
    db_user, ca_file FROM profiles";

fn read_profile(row: &Row<'_>) -> rusqlite::Result<Profile> {
    let port: i64 = row.get(5)?;
    Ok(Profile {
        id: row.get(0)?,
        account_id: row.get(1)?,
        project_ref: row.get(2)?,
        name: row.get(3)?,
        host: row.get(4)?,
        port: u16::try_from(port).map_err(|_| rusqlite::Error::IntegralValueOutOfRange(5, port))?,
        database: row.get(6)?,
        user: row.get(7)?,
        ca_file: row.get::<_, Option<String>>(8)?.map(PathBuf::from),
    })
}

fn migrate(conn: &mut Connection) -> Result<(), StoreError> {
    let current: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    if current > MIGRATIONS.len() as i64 {
        return Err(StoreError::NewerSchema);
    }
    for (index, sql) in MIGRATIONS.iter().enumerate().skip(current as usize) {
        let transaction = conn.transaction()?;
        transaction.execute_batch(sql)?;
        transaction.execute_batch(&format!("PRAGMA user_version = {}", index + 1))?;
        transaction.commit()?;
    }
    Ok(())
}

pub(crate) fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs() as i64)
}

fn random_id() -> String {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).expect("the operating system provides randomness");
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(unix)]
fn restrict(path: &Path, mode: u32) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    fs::set_permissions(path, fs::Permissions::from_mode(mode))
}

#[cfg(not(unix))]
fn restrict(_: &Path, _: u32) -> std::io::Result<()> {
    Ok(())
}

/// The default location: the platform's per-user data folder.
pub fn default_path() -> Option<PathBuf> {
    dirs::data_dir().map(|dir| dir.join("RustBase").join("rustbase.sqlite3"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const REF: &str = "abcdefghijklmnopqrst";

    fn endpoint(host: &str) -> Endpoint {
        Endpoint {
            host: host.into(),
            port: 5432,
            database: "postgres".into(),
            user: "reader".into(),
            ca_file: None,
        }
    }

    fn profile(account: Option<&Account>, name: &str, host: &str) -> Profile {
        Profile::new(
            account.map(|a| a.id.clone()),
            account.map(|_| REF.to_owned()),
            name,
            &endpoint(host),
        )
    }

    #[test]
    fn creates_the_schema_once_and_reopens_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("data").join("rustbase.sqlite3");
        let id = {
            let store = Store::open(&path).unwrap();
            assert_eq!(store.schema_version().unwrap(), MIGRATIONS.len() as i64);
            store.add_account("Work").unwrap().id
        };
        let store = Store::open(&path).unwrap();
        assert_eq!(store.accounts().unwrap()[0].id, id);
    }

    #[cfg(unix)]
    #[test]
    fn the_database_is_private_to_the_user() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("rustbase.sqlite3");
        let store = Store::open(&path).unwrap();
        store.add_account("Work").unwrap();
        for file in [path.clone(), path.with_extension("sqlite3-wal")] {
            if let Ok(metadata) = fs::metadata(&file) {
                assert_eq!(metadata.permissions().mode() & 0o077, 0, "{file:?}");
            }
        }
        assert_eq!(
            fs::metadata(dir.path()).unwrap().permissions().mode() & 0o077,
            0
        );
    }

    #[test]
    fn sets_a_corrupt_file_aside_instead_of_deleting_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("rustbase.sqlite3");
        fs::write(&path, b"this is definitely not a database file, only text").unwrap();
        let store = Store::open(&path).unwrap();
        assert!(store.accounts().unwrap().is_empty());
        let kept: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name().to_string_lossy().contains(".corrupt-"))
            .collect();
        assert_eq!(kept.len(), 1);
    }

    #[test]
    fn refuses_a_newer_schema_and_leaves_it_alone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("rustbase.sqlite3");
        {
            let conn = Connection::open(&path).unwrap();
            conn.execute_batch(&format!("PRAGMA user_version = {}", MIGRATIONS.len() + 5))
                .unwrap();
        }
        assert!(matches!(Store::open(&path), Err(StoreError::NewerSchema)));
        assert!(path.exists());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn saves_profiles_and_dedupes_by_identity() {
        let store = Store::open_in_memory().unwrap();
        let account = store.add_account("Work").unwrap();
        let first = store
            .save_profile(&profile(Some(&account), "Prod", "db.example.com"))
            .unwrap();
        let again = store
            .save_profile(&profile(Some(&account), "Prod (renamed)", "db.example.com"))
            .unwrap();
        assert_eq!(again.id, first.id);
        assert_eq!(again.name, "Prod (renamed)");
        store
            .save_profile(&profile(Some(&account), "Pooler", "pool.example.com"))
            .unwrap();
        assert_eq!(store.profiles().unwrap().len(), 2);
        assert_eq!(
            store.profile(&first.id).unwrap().unwrap().host,
            "db.example.com"
        );
        assert_eq!(
            first.endpoint().keychain_key(),
            again.endpoint().keychain_key()
        );
    }

    /// A profile for the same account and project, with free-form database and
    /// user names, which are the only fields that may hold any character.
    fn named(account: &Account, database: &str, user: &str) -> Profile {
        let mut profile = profile(Some(account), "Prod", "db.example.com");
        profile.database = database.into();
        profile.user = user.into();
        profile
    }

    #[test]
    fn databases_and_users_that_share_a_separator_stay_apart() {
        let store = Store::open_in_memory().unwrap();
        let account = store.add_account("Work").unwrap();
        // Joined with `|`, both of these were "...|a|b|c".
        let first = store.save_profile(&named(&account, "a|b", "c")).unwrap();
        let second = store.save_profile(&named(&account, "a", "b|c")).unwrap();
        assert_ne!(first.id, second.id);
        assert_eq!((first.database.as_str(), first.user.as_str()), ("a|b", "c"));
        assert_eq!(
            (second.database.as_str(), second.user.as_str()),
            ("a", "b|c")
        );
        assert_eq!(store.profiles().unwrap().len(), 2);
    }

    #[test]
    fn identity_is_unambiguous_for_awkward_names() {
        // Separators of the old and new schemes, digits that look like a
        // length, an absent marker and a whole encoded field. Names are every
        // one or two of these joined, so a name can hold a separator in the
        // middle, which is how the old scheme collided.
        let parts = ["a", "b", "|", ";", ":", "1", "-", "1:a;", "v2;"];
        let mut names = std::collections::BTreeSet::new();
        for first in parts {
            names.insert(first.to_owned());
            for second in parts {
                names.insert(format!("{first}{second}"));
            }
        }
        let mut seen = std::collections::HashMap::new();
        for database in &names {
            for user in &names {
                let identity = identity_of(Some("acct"), Some(REF), "h", 5432, database, user);
                if let Some(other) = seen.insert(identity, (database.clone(), user.clone())) {
                    panic!("{other:?} and {:?} share an identity", (database, user));
                }
            }
        }
        assert!(seen.len() > 5_000);
    }

    #[test]
    fn an_absent_account_or_project_is_not_an_empty_one() {
        assert_ne!(
            identity_of(None, None, "h", 1, "d", "u"),
            identity_of(Some(""), Some(""), "h", 1, "d", "u")
        );
        assert_ne!(
            identity_of(None, Some("x"), "h", 1, "d", "u"),
            identity_of(Some("x"), None, "h", 1, "d", "u")
        );
    }

    #[test]
    fn identities_saved_by_an_older_build_are_rewritten_on_open() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("rustbase.sqlite3");
        let (account, saved) = {
            let store = Store::open(&path).unwrap();
            let account = store.add_account("Work").unwrap();
            let saved = store.save_profile(&named(&account, "a|b", "c")).unwrap();
            // What the old code stored for it.
            store
                .conn()
                .execute(
                    "UPDATE profiles SET identity = ?1 WHERE id = ?2",
                    params![
                        format!("{}|{REF}|db.example.com|5432|a|b|c", account.id),
                        saved.id
                    ],
                )
                .unwrap();
            (account, saved)
        };
        let store = Store::open(&path).unwrap();
        let identity: String = store
            .conn()
            .query_row("SELECT identity FROM profiles", [], |row| row.get(0))
            .unwrap();
        assert_eq!(identity, named(&account, "a|b", "c").identity());
        // The same connection still dedupes, and the old collision partner no
        // longer lands on it.
        let again = store.save_profile(&named(&account, "a|b", "c")).unwrap();
        assert_eq!(again.id, saved.id);
        let other = store.save_profile(&named(&account, "a", "b|c")).unwrap();
        assert_ne!(other.id, saved.id);
        assert_eq!(store.profiles().unwrap().len(), 2);
        // Opening again changes nothing.
        drop(store);
        let store = Store::open(&path).unwrap();
        assert_eq!(store.profiles().unwrap().len(), 2);
    }

    #[test]
    fn standalone_profiles_do_not_need_an_account() {
        let store = Store::open_in_memory().unwrap();
        let saved = store
            .save_profile(&profile(None, "Local", "localhost"))
            .unwrap();
        assert!(saved.account_id.is_none() && saved.project_ref.is_none());
    }

    #[test]
    fn removing_an_account_removes_its_profiles_only() {
        let store = Store::open_in_memory().unwrap();
        let a = store.add_account("A").unwrap();
        let b = store.add_account("B").unwrap();
        store
            .save_profile(&profile(Some(&a), "A prod", "a.example.com"))
            .unwrap();
        store
            .save_profile(&profile(Some(&b), "B prod", "b.example.com"))
            .unwrap();
        store
            .save_profile(&profile(None, "Local", "localhost"))
            .unwrap();
        assert!(store.remove_account(&a.id).unwrap());
        let names: Vec<_> = store
            .profiles()
            .unwrap()
            .into_iter()
            .map(|p| p.name)
            .collect();
        assert_eq!(names, ["B prod", "Local"]);
        assert!(!store.remove_account(&a.id).unwrap());
    }

    #[test]
    fn rejects_invalid_profiles() {
        let store = Store::open_in_memory().unwrap();
        let mut bad = profile(None, "Local", "local host");
        assert!(store.save_profile(&bad).is_err());
        bad = profile(None, "  ", "localhost");
        assert!(store.save_profile(&bad).is_err());
        bad = profile(None, "Ok", "localhost");
        bad.project_ref = Some("../etc".into());
        assert!(store.save_profile(&bad).is_err());
        assert!(store.add_account("   ").is_err());
        assert!(store.profiles().unwrap().is_empty());
    }

    #[test]
    fn no_secret_columns_exist() {
        // The schema is the contract: nothing here can hold a token or a
        // password, so a leaked database file leaks no credential.
        let store = Store::open_in_memory().unwrap();
        let conn = store.conn();
        let mut columns = Vec::new();
        for table in ["accounts", "profiles", "cached_discovery", "cached_catalog"] {
            let mut statement = conn
                .prepare(&format!("PRAGMA table_info({table})"))
                .unwrap();
            columns.extend(
                statement
                    .query_map([], |row| row.get::<_, String>(1))
                    .unwrap()
                    .map(Result::unwrap),
            );
        }
        for name in columns {
            for forbidden in ["token", "password", "secret"] {
                assert!(!name.contains(forbidden), "{name}");
            }
        }
    }

    #[test]
    fn ids_are_unique_and_unguessable_in_shape() {
        let a = random_id();
        assert_eq!(a.len(), 32);
        assert_ne!(a, random_id());
    }
}
