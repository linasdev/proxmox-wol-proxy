use axum::http::HeaderValue;
use sha2::{Digest, Sha256};

use crate::authentication::PwpMethodAuthenticator;
use crate::authentication::settings::PwpStaticTokenAuthenticationSettings;
use crate::error::PwpError;

pub struct PwpStaticTokenMethodAuthenticator {
    hash: String,
}

impl PwpStaticTokenMethodAuthenticator {
    pub fn new(settings: PwpStaticTokenAuthenticationSettings) -> Result<Self, PwpError> {
        let hash = settings.hash;

        if !is_valid_sha256_hex_hash(&hash) {
            return Err(PwpError::InvalidAuthenticationConfiguration);
        }

        Ok(Self { hash })
    }
}

impl PwpMethodAuthenticator for PwpStaticTokenMethodAuthenticator {
    fn authenticate(
        &self,
        proxy_authorization_header_value: Option<&HeaderValue>,
    ) -> Result<(), PwpError> {
        let Some(proxy_authorization_header_value) = proxy_authorization_header_value else {
            return Err(PwpError::MissingBearerToken);
        };

        let Ok(proxy_authorization_header_value) = proxy_authorization_header_value.to_str() else {
            return Err(PwpError::MissingBearerToken);
        };

        let Some(bearer_token) = proxy_authorization_header_value.strip_prefix("Bearer ") else {
            return Err(PwpError::MissingBearerToken);
        };

        if verify_hash(&self.hash, bearer_token) {
            Ok(())
        } else {
            Err(PwpError::InvalidBearerToken)
        }
    }
}

fn is_valid_sha256_hex_hash(hash: &str) -> bool {
    hash.len() == 64 && hash.chars().all(|c| c.is_ascii_hexdigit())
}

fn sha256_hex(token: &str) -> String {
    hex::encode(Sha256::digest(token.as_bytes()))
}

fn verify_hash(hash: &str, token: &str) -> bool {
    let computed = sha256_hex(token);

    // Constant-time comparison.
    if computed.len() != hash.len() {
        return false;
    }
    let mut diff = 0u8;
    for (a, b) in computed.bytes().zip(hash.bytes()) {
        diff |= a ^ b;
    }
    diff == 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use googletest::prelude::*;

    fn settings_with_hash(hash: String) -> PwpStaticTokenAuthenticationSettings {
        PwpStaticTokenAuthenticationSettings { hash }
    }

    #[test]
    fn rejects_unsupported_hash_format() {
        let settings = settings_with_hash("not-a-hash".to_string());

        let result = PwpStaticTokenMethodAuthenticator::new(settings).map(|_| ());
        assert_that!(
            result,
            err(matches_pattern!(
                PwpError::InvalidAuthenticationConfiguration
            ))
        );
    }

    #[test]
    fn rejects_malformed_hex_hash() {
        let settings = settings_with_hash("zz".to_string() + &"a".repeat(62));

        let result = PwpStaticTokenMethodAuthenticator::new(settings).map(|_| ());
        assert_that!(
            result,
            err(matches_pattern!(
                PwpError::InvalidAuthenticationConfiguration
            ))
        );
    }

    #[test]
    fn rejects_wrong_length_hash() {
        let settings = settings_with_hash("a".repeat(63));

        let result = PwpStaticTokenMethodAuthenticator::new(settings).map(|_| ());
        assert_that!(
            result,
            err(matches_pattern!(
                PwpError::InvalidAuthenticationConfiguration
            ))
        );
    }

    #[test]
    fn authenticates_valid_token() {
        let settings = settings_with_hash(sha256_hex("correct-token"));
        let authenticator = PwpStaticTokenMethodAuthenticator::new(settings).unwrap();

        let value = HeaderValue::from_static("Bearer correct-token");
        let result = authenticator.authenticate(Some(&value));
        assert_that!(result, ok(eq(())));
    }

    #[test]
    fn rejects_wrong_token() {
        let settings = settings_with_hash(sha256_hex("correct-token"));
        let authenticator = PwpStaticTokenMethodAuthenticator::new(settings).unwrap();

        let value = HeaderValue::from_static("Bearer wrong-token");
        let result = authenticator.authenticate(Some(&value));
        assert_that!(result, err(matches_pattern!(PwpError::InvalidBearerToken)));
    }

    #[test]
    fn rejects_missing_authorization_header() {
        let settings = settings_with_hash(sha256_hex("correct-token"));
        let authenticator = PwpStaticTokenMethodAuthenticator::new(settings).unwrap();

        let result = authenticator.authenticate(None);
        assert_that!(result, err(matches_pattern!(PwpError::MissingBearerToken)));
    }

    #[test]
    fn rejects_non_bearer_authorization_header() {
        let settings = settings_with_hash(sha256_hex("correct-token"));
        let authenticator = PwpStaticTokenMethodAuthenticator::new(settings).unwrap();

        let value = HeaderValue::from_static("Basic dXNlcjpwYXNz");
        let result = authenticator.authenticate(Some(&value));
        assert_that!(result, err(matches_pattern!(PwpError::MissingBearerToken)));
    }
}
