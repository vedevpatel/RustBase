pub mod accounts;
pub mod cache;
pub mod credentials;
pub mod keychain;
pub mod management;
pub mod pane;
// Also built for the native fixtures, which serve canned API responses.
#[cfg(any(test, feature = "trace"))]
#[allow(
    dead_code,
    reason = "shared by unit tests and the native fixtures; each uses a different part"
)]
mod mock;
pub mod store;
pub mod switcher;
pub mod token;
pub mod workspace;

use std::sync::Arc;

use store::{Store, default_path};

/// Where the database lives. `RUSTBASE_DATA_DIR` chooses another folder.
/// Scripted benchmark and check runs (`isolated`) must not read or write the
/// user's data, so without that variable they get no file at all.
fn store_path(isolated: bool, data_dir: Option<std::path::PathBuf>) -> Option<std::path::PathBuf> {
    match (data_dir, isolated) {
        (Some(directory), _) => Some(directory.join("rustbase.sqlite3")),
        (None, true) => None,
        (None, false) => default_path(),
    }
}

/// Opens the local database. Returns the store and, when the real database
/// could not be used, a notice for the user: the app still runs against a
/// temporary in-memory one so nothing else is blocked.
pub fn open_store(isolated: bool) -> (Arc<Store>, Option<String>) {
    open_at(store_path(
        isolated,
        std::env::var_os("RUSTBASE_DATA_DIR").map(Into::into),
    ))
}

fn open_at(path: Option<std::path::PathBuf>) -> (Arc<Store>, Option<String>) {
    let (store, notice) = match path {
        Some(path) => match Store::open(&path) {
            Ok(store) => (store, None),
            Err(error) => (
                Store::open_in_memory().expect("an in-memory database always opens"),
                Some(format!(
                    "{error} Projects and cached data will not be saved this session."
                )),
            ),
        },
        None => (
            Store::open_in_memory().expect("an in-memory database always opens"),
            None,
        ),
    };
    (Arc::new(store), notice)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scripted_runs_leave_user_data_alone() {
        assert_eq!(store_path(true, None), None);
        assert_eq!(
            store_path(true, Some("/tmp/x".into())),
            Some("/tmp/x/rustbase.sqlite3".into())
        );
    }

    #[test]
    fn a_working_database_has_no_notice() {
        let dir = tempfile::tempdir().unwrap();
        let (store, notice) = open_at(Some(dir.path().join("rustbase.sqlite3")));
        assert!(notice.is_none());
        assert!(store.accounts().unwrap().is_empty());
        assert!(dir.path().join("rustbase.sqlite3").exists());
    }

    #[test]
    fn an_unusable_database_falls_back_with_a_notice() {
        let dir = tempfile::tempdir().unwrap();
        // A file where the data folder should be.
        let blocked = dir.path().join("blocked");
        std::fs::write(&blocked, b"").unwrap();
        let (store, notice) = open_at(Some(blocked.join("rustbase.sqlite3")));
        assert!(notice.unwrap().contains("will not be saved"));
        // Still usable for the session.
        assert!(store.accounts().unwrap().is_empty());
    }
}
