use crate::authentication::method::noop::PwpNoopMethodAuthenticator;
use crate::authentication::method::static_token::PwpStaticTokenMethodAuthenticator;
use crate::authentication::settings::{PwpAuthenticationMethod, PwpAuthenticationSettings};
use crate::error::PwpError;
use axum::http::HeaderValue;
use std::sync::Arc;

pub mod method;
pub mod settings;

pub trait PwpMethodAuthenticator: Send + Sync {
    fn authenticate(
        &self,
        proxy_authorization_header_value: Option<&HeaderValue>,
    ) -> Result<(), PwpError>;
}

pub struct PwpRootAuthenticator {
    method_authenticator: Box<dyn PwpMethodAuthenticator>,
}

impl PwpRootAuthenticator {
    pub fn new(
        settings: Option<PwpAuthenticationSettings>,
    ) -> Result<Arc<PwpRootAuthenticator>, PwpError> {
        let method_authenticator: Box<dyn PwpMethodAuthenticator> = match settings {
            Some(authentication_settings) => match authentication_settings.method {
                PwpAuthenticationMethod::StaticToken => {
                    let static_token_settings = authentication_settings
                        .static_token
                        .ok_or(PwpError::MissingAuthenticationConfiguration)?;

                    let authenticator =
                        PwpStaticTokenMethodAuthenticator::new(static_token_settings)?;

                    Box::new(authenticator)
                }
            },
            None => Box::new(PwpNoopMethodAuthenticator),
        };

        Ok(Arc::new(Self {
            method_authenticator,
        }))
    }

    pub fn authenticate(
        &self,
        proxy_authorization_header_values: Vec<&HeaderValue>,
    ) -> Result<(), PwpError> {
        if proxy_authorization_header_values.len() > 1 {
            return Err(PwpError::DuplicateProxyAuthorizationHeader);
        }

        self.method_authenticator
            .authenticate(proxy_authorization_header_values.first().copied())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use googletest::prelude::*;

    #[test]
    fn rejects_duplicate_authorization_header() {
        let authenticator = PwpRootAuthenticator::new(None).unwrap();

        let first_value = HeaderValue::from_static("Bearer correct-token");
        let second_value = HeaderValue::from_static("Bearer correct-token");
        let result = authenticator.authenticate(vec![&first_value, &second_value]);
        assert_that!(
            result,
            matches_pattern!(Err(matches_pattern!(
                PwpError::DuplicateProxyAuthorizationHeader
            )))
        );
    }
}
