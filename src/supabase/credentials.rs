//! Where secrets live.
//!
//! Access tokens and database passwords go to the operating system's secure
//! store, never to the SQLite file. The store is a trait so the logic here
//! can be tested without a keychain, and so the app can supply an adapter
//! over GPUI's credential API, which needs an application context.

use std::fmt;

use zeroize::Zeroizing;

use super::token::AccessToken;

pub type Secret = Zeroizing<Vec<u8>>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SecretError {
    /// The OS secure store could not be used. The user can still enter the
    /// secret by hand.
    Unavailable,
    /// The stored value is not something this app wrote.
    Corrupt,
}

impl fmt::Display for SecretError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Unavailable => "The OS keychain is unavailable.",
            Self::Corrupt => "The saved credential could not be read.",
        })
    }
}

/// An OS secure store: a keychain on macOS.
///
/// Entries are addressed by `key`. `owner` is stored alongside the secret so
/// that a reader can check it belongs to who it expects.
#[allow(async_fn_in_trait)]
pub trait SecretStore {
    async fn read(&self, key: &str) -> Result<Option<(String, Secret)>, SecretError>;
    async fn write(&self, key: &str, owner: &str, secret: &[u8]) -> Result<(), SecretError>;
    async fn delete(&self, key: &str) -> Result<(), SecretError>;
}

impl<S: SecretStore> SecretStore for std::rc::Rc<S> {
    async fn read(&self, key: &str) -> Result<Option<(String, Secret)>, SecretError> {
        (**self).read(key).await
    }
    async fn write(&self, key: &str, owner: &str, secret: &[u8]) -> Result<(), SecretError> {
        (**self).write(key, owner, secret).await
    }
    async fn delete(&self, key: &str) -> Result<(), SecretError> {
        (**self).delete(key).await
    }
}

fn token_key(account_id: &str) -> String {
    // Length-prefixed like the PostgreSQL password keys, so no account id
    // can be crafted to collide with another entry.
    format!("rustbase-supabase-token:{}:{account_id}", account_id.len())
}

/// Stores one personal access token per account.
pub struct TokenVault<S> {
    secrets: S,
}

impl<S: SecretStore> TokenVault<S> {
    pub fn new(secrets: S) -> Self {
        Self { secrets }
    }

    pub async fn save(&self, account_id: &str, token: &AccessToken) -> Result<(), SecretError> {
        self.secrets
            .write(
                &token_key(account_id),
                account_id,
                token.expose().as_bytes(),
            )
            .await
    }

    /// `Ok(None)` when no token is saved for the account.
    pub async fn load(&self, account_id: &str) -> Result<Option<AccessToken>, SecretError> {
        let Some((owner, secret)) = self.secrets.read(&token_key(account_id)).await? else {
            return Ok(None);
        };
        if owner != account_id {
            return Err(SecretError::Corrupt);
        }
        let text = std::str::from_utf8(&secret).map_err(|_| SecretError::Corrupt)?;
        AccessToken::parse(text)
            .map(Some)
            .map_err(|_| SecretError::Corrupt)
    }

    pub async fn forget(&self, account_id: &str) -> Result<(), SecretError> {
        self.secrets.delete(&token_key(account_id)).await
    }
}

#[cfg(any(test, feature = "trace"))]
#[allow(
    dead_code,
    reason = "shared by unit tests and the native fixtures; each uses a different part"
)]
pub mod memory {
    use std::collections::HashMap;
    use std::sync::Mutex;

    use super::*;

    /// An in-process stand-in for the keychain.
    #[derive(Default)]
    pub struct MemorySecrets {
        entries: Mutex<HashMap<String, (String, Vec<u8>)>>,
        pub unavailable: std::sync::atomic::AtomicBool,
        /// Only deletion fails, as when the keychain refuses to remove an item.
        pub fail_delete: std::sync::atomic::AtomicBool,
        /// Writes wait while this is set, as a slow keychain does. A write
        /// that resumes afterwards still sees `unavailable`.
        pub hold_write: std::sync::atomic::AtomicBool,
        /// Reads wait while this is set, then answer with what was stored when
        /// they started, as a slow keychain does: a write made meanwhile is
        /// not in the answer.
        pub hold_read: std::sync::atomic::AtomicBool,
        /// How many times each key was read.
        reads: Mutex<HashMap<String, usize>>,
    }

    /// Gives other tasks a turn, and asks to be polled again.
    struct Yield(bool);

    impl std::future::Future for Yield {
        type Output = ();

        fn poll(
            mut self: std::pin::Pin<&mut Self>,
            cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<()> {
            if self.0 {
                return std::task::Poll::Ready(());
            }
            self.0 = true;
            cx.waker().wake_by_ref();
            std::task::Poll::Pending
        }
    }

    impl MemorySecrets {
        /// How many times an account's token has been read.
        pub fn token_reads(&self, account_id: &str) -> usize {
            let key = token_key(account_id);
            self.reads.lock().unwrap().get(&key).copied().unwrap_or(0)
        }

        /// How many reads of any key there have been.
        pub fn total_reads(&self) -> usize {
            self.reads.lock().unwrap().values().sum()
        }

        pub fn keys(&self) -> Vec<String> {
            self.entries.lock().unwrap().keys().cloned().collect()
        }

        fn check(&self) -> Result<(), SecretError> {
            if self.unavailable.load(std::sync::atomic::Ordering::SeqCst) {
                Err(SecretError::Unavailable)
            } else {
                Ok(())
            }
        }
    }

    impl SecretStore for MemorySecrets {
        async fn read(&self, key: &str) -> Result<Option<(String, Secret)>, SecretError> {
            *self
                .reads
                .lock()
                .unwrap()
                .entry(key.to_owned())
                .or_default() += 1;
            self.check()?;
            let found = self
                .entries
                .lock()
                .unwrap()
                .get(key)
                .map(|(owner, secret)| (owner.clone(), Secret::new(secret.clone())));
            while self.hold_read.load(std::sync::atomic::Ordering::SeqCst) {
                Yield(false).await;
            }
            Ok(found)
        }

        async fn write(&self, key: &str, owner: &str, secret: &[u8]) -> Result<(), SecretError> {
            while self.hold_write.load(std::sync::atomic::Ordering::SeqCst) {
                Yield(false).await;
            }
            self.check()?;
            self.entries
                .lock()
                .unwrap()
                .insert(key.to_owned(), (owner.to_owned(), secret.to_vec()));
            Ok(())
        }

        async fn delete(&self, key: &str) -> Result<(), SecretError> {
            self.check()?;
            if self.fail_delete.load(std::sync::atomic::Ordering::SeqCst) {
                return Err(SecretError::Unavailable);
            }
            self.entries.lock().unwrap().remove(key);
            Ok(())
        }
    }

    impl SecretStore for &MemorySecrets {
        async fn read(&self, key: &str) -> Result<Option<(String, Secret)>, SecretError> {
            (*self).read(key).await
        }
        async fn write(&self, key: &str, owner: &str, secret: &[u8]) -> Result<(), SecretError> {
            (*self).write(key, owner, secret).await
        }
        async fn delete(&self, key: &str) -> Result<(), SecretError> {
            (*self).delete(key).await
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering;

    use super::memory::MemorySecrets;
    use super::*;

    fn token(value: &str) -> AccessToken {
        AccessToken::parse(value).unwrap()
    }

    #[tokio::test]
    async fn round_trips_and_isolates_accounts() {
        let secrets = MemorySecrets::default();
        let vault = TokenVault::new(&secrets);
        vault.save("a1", &token("sbp_first")).await.unwrap();
        vault.save("a2", &token("sbp_second")).await.unwrap();
        assert_eq!(
            vault.load("a1").await.unwrap().unwrap().expose(),
            "sbp_first"
        );
        assert_eq!(
            vault.load("a2").await.unwrap().unwrap().expose(),
            "sbp_second"
        );
        assert!(vault.load("a3").await.unwrap().is_none());

        vault.forget("a1").await.unwrap();
        assert!(vault.load("a1").await.unwrap().is_none());
        assert!(vault.load("a2").await.unwrap().is_some());
    }

    #[tokio::test]
    async fn keys_cannot_collide_across_accounts() {
        // Without a length prefix "1:2" under "x" could equal "2" under "x:1".
        assert_ne!(token_key("1:2"), token_key("2"));
        assert_ne!(token_key("a:b"), token_key("a"));
    }

    #[tokio::test]
    async fn refuses_an_entry_owned_by_another_account() {
        let secrets = MemorySecrets::default();
        secrets
            .write(&token_key("a1"), "someone-else", b"sbp_x")
            .await
            .unwrap();
        let vault = TokenVault::new(&secrets);
        assert_eq!(vault.load("a1").await.unwrap_err(), SecretError::Corrupt);
    }

    #[tokio::test]
    async fn rejects_a_stored_value_that_is_not_a_token() {
        let secrets = MemorySecrets::default();
        secrets
            .write(&token_key("a1"), "a1", &[0xff, 0xfe])
            .await
            .unwrap();
        let vault = TokenVault::new(&secrets);
        assert_eq!(vault.load("a1").await.unwrap_err(), SecretError::Corrupt);
    }

    #[tokio::test]
    async fn reports_an_unavailable_keychain_without_losing_state() {
        let secrets = MemorySecrets::default();
        let vault = TokenVault::new(&secrets);
        vault.save("a1", &token("sbp_first")).await.unwrap();
        secrets.unavailable.store(true, Ordering::SeqCst);
        assert_eq!(
            vault.load("a1").await.unwrap_err(),
            SecretError::Unavailable
        );
        assert_eq!(
            vault.save("a1", &token("sbp_other")).await.unwrap_err(),
            SecretError::Unavailable
        );
        secrets.unavailable.store(false, Ordering::SeqCst);
        assert_eq!(
            vault.load("a1").await.unwrap().unwrap().expose(),
            "sbp_first"
        );
    }

    #[tokio::test]
    async fn a_failed_deletion_keeps_the_token_and_can_be_retried() {
        let secrets = MemorySecrets::default();
        let vault = TokenVault::new(&secrets);
        vault.save("a1", &token("sbp_first")).await.unwrap();

        secrets.fail_delete.store(true, Ordering::SeqCst);
        assert_eq!(
            vault.forget("a1").await.unwrap_err(),
            SecretError::Unavailable
        );
        // Nothing was lost by the failure: the token is still there to use.
        assert_eq!(
            vault.load("a1").await.unwrap().unwrap().expose(),
            "sbp_first"
        );

        secrets.fail_delete.store(false, Ordering::SeqCst);
        vault.forget("a1").await.unwrap();
        assert!(vault.load("a1").await.unwrap().is_none());
        // Forgetting what is already gone is not an error, so a retry after a
        // partly finished attempt succeeds.
        vault.forget("a1").await.unwrap();
    }
}
