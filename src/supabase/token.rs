use std::fmt;

use zeroize::Zeroizing;

const MAX_TOKEN_BYTES: usize = 512;

#[derive(Debug, PartialEq, Eq)]
pub enum TokenError {
    Empty,
    TooLong,
    /// Whitespace, control characters or non-ASCII text. Usually a bad paste.
    Malformed,
    /// A project API key (a JWT), which the Management API does not accept.
    ProjectApiKey,
}

impl fmt::Display for TokenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Empty => "Enter a Supabase access token.",
            Self::TooLong => "That is too long to be a Supabase access token.",
            Self::Malformed => {
                "The access token contains spaces or unsupported characters. Paste it again."
            }
            Self::ProjectApiKey => {
                "That looks like a project API key. Create a personal access token in the \
                 Supabase dashboard instead."
            }
        })
    }
}

/// A Supabase personal access token, scoped or not.
///
/// The token is wiped from memory when dropped and never appears in `Debug`
/// output, so it cannot reach a log through a derived impl.
///
/// The OpenAPI document does not specify a token format, so only structure
/// is checked here: the server decides whether the token is valid.
pub struct AccessToken(Zeroizing<String>);

impl AccessToken {
    pub fn parse(raw: &str) -> Result<Self, TokenError> {
        let raw = raw.trim();
        if raw.is_empty() {
            return Err(TokenError::Empty);
        }
        if raw.len() > MAX_TOKEN_BYTES {
            return Err(TokenError::TooLong);
        }
        if !raw.bytes().all(|byte| byte.is_ascii_graphic()) {
            return Err(TokenError::Malformed);
        }
        if raw.starts_with("eyJ") {
            return Err(TokenError::ProjectApiKey);
        }
        Ok(Self(Zeroizing::new(raw.to_owned())))
    }

    /// The raw secret, for the keychain and for building a request header.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for AccessToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("AccessToken(<redacted>)")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_a_plausible_token_and_trims_the_paste() {
        let token = AccessToken::parse("  sbp_0123456789abcdef \n").unwrap();
        assert_eq!(token.expose(), "sbp_0123456789abcdef");
    }

    #[test]
    fn rejects_malformed_input() {
        assert_eq!(AccessToken::parse(" \n").unwrap_err(), TokenError::Empty);
        assert_eq!(
            AccessToken::parse("sbp_ab cd").unwrap_err(),
            TokenError::Malformed
        );
        assert_eq!(
            AccessToken::parse("sbp_é").unwrap_err(),
            TokenError::Malformed
        );
        assert_eq!(
            AccessToken::parse(&"a".repeat(513)).unwrap_err(),
            TokenError::TooLong
        );
        assert_eq!(
            AccessToken::parse("eyJhbGciOiJIUzI1NiJ9.e30.sig").unwrap_err(),
            TokenError::ProjectApiKey
        );
    }

    #[test]
    fn debug_output_never_contains_the_secret() {
        let token = AccessToken::parse("sbp_supersecret").unwrap();
        assert!(!format!("{token:?}").contains("supersecret"));
    }
}
