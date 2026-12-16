//! The OS keychain, through GPUI's credential API.
//!
//! GPUI reaches the keychain through an application context, so the adapter
//! holds an `AsyncApp` and enters it for each call. Futures here are not
//! `Send`, which the `SecretStore` trait allows.

#[cfg(feature = "trace")]
use gpui_kit::App;
use gpui_kit::AsyncApp;

use super::credentials::{Secret, SecretError, SecretStore};

pub struct GpuiSecrets {
    cx: AsyncApp,
}

impl GpuiSecrets {
    pub fn new(cx: AsyncApp) -> Self {
        Self { cx }
    }
}

/// Keychain errors carry an OS status code and never the secret, so tracing
/// builds print them to explain a failure.
fn unavailable(error: &impl std::fmt::Display) -> SecretError {
    #[cfg(feature = "trace")]
    eprintln!("keychain: {error}");
    #[cfg(not(feature = "trace"))]
    let _ = error;
    SecretError::Unavailable
}

impl SecretStore for GpuiSecrets {
    async fn read(&self, key: &str) -> Result<Option<(String, Secret)>, SecretError> {
        let task = self.cx.update(|cx| cx.read_credentials(key));
        match task.await {
            Ok(entry) => Ok(entry.map(|(owner, secret)| (owner, Secret::new(secret)))),
            Err(error) => Err(unavailable(&error)),
        }
    }

    async fn write(&self, key: &str, owner: &str, secret: &[u8]) -> Result<(), SecretError> {
        let task = self
            .cx
            .update(|cx| cx.write_credentials(key, owner, secret));
        task.await.map_err(|error| unavailable(&error))
    }

    async fn delete(&self, key: &str) -> Result<(), SecretError> {
        let task = self.cx.update(|cx| cx.delete_credentials(key));
        match task.await {
            Ok(()) => Ok(()),
            Err(error) => {
                // Deleting what is not there fails on some platforms. Ask the
                // keychain instead of reading the error: gone is what was wanted.
                match self.cx.update(|cx| cx.read_credentials(key)).await {
                    Ok(None) => Ok(()),
                    _ => Err(unavailable(&error)),
                }
            }
        }
    }
}

/// The keychain the app uses: the OS one, or an in-memory stand-in for
/// native fixtures, which must not write to a developer's keychain.
pub enum AppSecrets {
    Os(GpuiSecrets),
    #[cfg(feature = "trace")]
    Memory(super::credentials::memory::MemorySecrets),
}

impl SecretStore for AppSecrets {
    async fn read(&self, key: &str) -> Result<Option<(String, Secret)>, SecretError> {
        match self {
            Self::Os(secrets) => secrets.read(key).await,
            #[cfg(feature = "trace")]
            Self::Memory(secrets) => secrets.read(key).await,
        }
    }

    async fn write(&self, key: &str, owner: &str, secret: &[u8]) -> Result<(), SecretError> {
        match self {
            Self::Os(secrets) => secrets.write(key, owner, secret).await,
            #[cfg(feature = "trace")]
            Self::Memory(secrets) => secrets.write(key, owner, secret).await,
        }
    }

    async fn delete(&self, key: &str) -> Result<(), SecretError> {
        match self {
            Self::Os(secrets) => secrets.delete(key).await,
            #[cfg(feature = "trace")]
            Self::Memory(secrets) => secrets.delete(key).await,
        }
    }
}

/// Exercises the real OS keychain through `--script keychain-fixture`. Not
/// run in CI: it writes to the login keychain, under a throwaway account.
#[cfg(feature = "trace")]
pub fn run_fixture(cx: &mut App) {
    #[derive(Debug)]
    #[allow(dead_code, reason = "the fields are only printed, through Debug")]
    enum Failed {
        Check(&'static str),
        Keychain(SecretError),
    }
    impl From<SecretError> for Failed {
        fn from(error: SecretError) -> Self {
            Self::Keychain(error)
        }
    }

    use super::credentials::TokenVault;
    use super::token::AccessToken;

    // A keychain prompt nobody answers must not hang a script.
    std::thread::spawn(|| {
        std::thread::sleep(std::time::Duration::from_secs(45));
        eprintln!("keychain fixture: timed out (is a keychain prompt waiting?)");
        std::process::exit(1);
    });

    cx.spawn(async move |cx| {
        let account = format!("fixture-{}", super::store::now());
        let vault = TokenVault::new(GpuiSecrets::new(cx.clone()));
        let first = AccessToken::parse(&format!("sbp_{}", "a1".repeat(20))).unwrap();
        let second = AccessToken::parse(&format!("sbp_{}", "b2".repeat(20))).unwrap();

        let outcome = async {
            if vault.load(&account).await?.is_some() {
                return Err(Failed::Check("a fresh account already had a token"));
            }
            vault.save(&account, &first).await?;
            let loaded = vault
                .load(&account)
                .await?
                .ok_or(Failed::Check("saved token missing"))?;
            if loaded.expose() != first.expose() {
                return Err(Failed::Check("read back a different token"));
            }
            vault.save(&account, &second).await?;
            let loaded = vault
                .load(&account)
                .await?
                .ok_or(Failed::Check("replaced token missing"))?;
            if loaded.expose() != second.expose() {
                return Err(Failed::Check("saving again did not replace the token"));
            }
            vault.forget(&account).await?;
            if vault.load(&account).await?.is_some() {
                return Err(Failed::Check("token survived forget"));
            }
            // Forgetting what is not there is not an error.
            vault.forget(&account).await?;
            Ok::<(), Failed>(())
        }
        .await;

        match outcome {
            Ok(()) => {
                eprintln!("keychain fixture: ok");
                cx.update(|cx| cx.quit());
            }
            Err(error) => {
                // Leave nothing behind.
                let _ = vault.forget(&account).await;
                eprintln!("keychain fixture: FAILED: {error:?}");
                std::process::exit(1);
            }
        }
    })
    .detach();
}
