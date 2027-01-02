use crate::authentication::PwpMethodAuthenticator;
use crate::error::PwpError;
use axum::http::HeaderValue;

pub struct PwpNoopMethodAuthenticator;

impl PwpMethodAuthenticator for PwpNoopMethodAuthenticator {
    fn authenticate(&self, _: Option<&HeaderValue>) -> Result<(), PwpError> {
        Ok(())
    }
}
