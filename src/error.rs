use crate::manager::active_vm::PwpActiveVm;
use axum::http::header::ToStrError;
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use config::ConfigError;
use log::warn;
use std::fmt::{Display, Formatter, Write};
use std::net::AddrParseError;
use std::sync::Arc;
use tokio::io;

#[derive(Debug, Clone)]
pub enum PwpError {
    Config(Arc<ConfigError>),
    IO(Arc<io::Error>),
    SerdeJson(Arc<serde_json::Error>),
    InvalidProxyTargetHeader(Arc<ToStrError>),
    InvalidProxyUrlHeader(Arc<ToStrError>),
    AxumHttpError(Arc<axum::http::Error>),
    ProxyClientError(Arc<reqwest::Error>),
    ProxmoxClientError(Arc<reqwest::Error>),
    NonSuccessProxmoxResponse(StatusCode, Option<String>),
    InvalidProxmoxResponse(String),
    MissingProxyTarget(String),
    DuplicateProxyTargetName(String),
    ConflictingSharedVmMaxIdleSecs(u32),
    InvalidProxyTargetUrl(url::ParseError),
    InvalidHeaderUrl(url::ParseError),
    InvalidMacAddress(macaddr::ParseError),
    InvalidListenAddress(AddrParseError),
    InvalidBroadcastAddress(AddrParseError),
    InvalidTrustedProxyAddress(AddrParseError),
    InvalidCertificateFingerprint(hex::FromHexError),
    FailedToConfigureTlsClient(Arc<rustls::Error>),
    FailedToLoadRootCertificates(Arc<rustls_pki_types::pem::Error>),
    ProxmoxVmStartTimedOut(Option<PwpActiveVm>),
    MissingAuthenticationConfiguration,
    InvalidAuthenticationConfiguration,
    InvalidProxmoxAuthorizationHeader,
    IncompleteServerTlsDetails,
    FailedToLoadPrivateKey,
    MissingProxyTargetUrlHost,
    MissingProxyUrl,
    MissingOrDuplicateProxyTargetHeader,
    DuplicateProxyUrlHeader,
    DirectModeRequiresExactlyOneTarget(usize),
    ProxmoxNodeStartTimedOut,
    ProxmoxNodeBusy,
    DuplicateProxyAuthorizationHeader,
    MissingBearerToken,
    InvalidBearerToken,
    Forbidden,
}

impl Display for PwpError {
    fn fmt(&self, fmt: &mut Formatter<'_>) -> std::fmt::Result {
        match self {
            PwpError::Config(error) => write!(fmt, "Config error: {error}"),
            PwpError::IO(error) => write!(fmt, "IO error: {error}"),
            PwpError::SerdeJson(error) => write!(fmt, "Serde JSON error: {error}"),
            PwpError::InvalidProxyTargetHeader(error) => {
                write!(fmt, "Invalid proxy target header: {error}")
            }
            PwpError::InvalidProxyUrlHeader(error) => {
                write!(fmt, "Invalid proxy URL header: {error}")
            }
            PwpError::AxumHttpError(error) => write!(fmt, "Axum http error: {error}"),
            PwpError::ProxyClientError(error) => {
                write!(fmt, "Proxy client error: {}", format_reqwest_error(error))
            }
            PwpError::ProxmoxClientError(error) => {
                write!(fmt, "Proxmox client error: {}", format_reqwest_error(error))
            }
            PwpError::NonSuccessProxmoxResponse(status_code, body) => write!(
                fmt,
                "Non-success Proxmox response with status '{status_code}' and body: {body:?}"
            ),
            PwpError::InvalidProxmoxResponse(body) => {
                write!(fmt, "Invalid Proxmox response: {body}")
            }
            PwpError::MissingProxyTarget(name) => {
                write!(fmt, "Missing proxy target with name: {name}")
            }
            PwpError::DuplicateProxyTargetName(name) => {
                write!(fmt, "Duplicate proxy target name: {name}")
            }
            PwpError::ConflictingSharedVmMaxIdleSecs(vm_id) => {
                write!(
                    fmt,
                    "Proxy targets sharing VM '{vm_id}' have differing max-idle-secs"
                )
            }
            PwpError::InvalidProxyTargetUrl(error) => {
                write!(fmt, "Invalid proxy target URL: {error}")
            }
            PwpError::InvalidHeaderUrl(error) => write!(fmt, "Invalid header URL: {error}"),
            PwpError::InvalidMacAddress(error) => write!(fmt, "Invalid MAC address: {error}"),
            PwpError::InvalidListenAddress(error) => {
                write!(fmt, "Invalid listen address: {error}")
            }
            PwpError::InvalidBroadcastAddress(error) => {
                write!(fmt, "Invalid broadcast address: {error}")
            }
            PwpError::InvalidTrustedProxyAddress(error) => {
                write!(fmt, "Invalid trusted proxy address: {error}")
            }
            PwpError::InvalidCertificateFingerprint(error) => {
                write!(fmt, "Invalid certificate fingerprint: {error}")
            }
            PwpError::FailedToConfigureTlsClient(error) => {
                write!(fmt, "Failed to configure TLS client: {error}")
            }
            PwpError::FailedToLoadRootCertificates(error) => {
                write!(fmt, "Failed to load root certificates: {error}")
            }
            PwpError::ProxmoxVmStartTimedOut(_) => write!(fmt, "Proxmox VM start timed out"),
            PwpError::MissingAuthenticationConfiguration => {
                write!(fmt, "Missing authentication configuration")
            }
            PwpError::InvalidAuthenticationConfiguration => {
                write!(fmt, "Invalid authentication configuration")
            }
            PwpError::InvalidProxmoxAuthorizationHeader => {
                write!(fmt, "Invalid Proxmox authorization header")
            }
            PwpError::IncompleteServerTlsDetails => write!(fmt, "Incomplete server TLS details"),
            PwpError::FailedToLoadPrivateKey => write!(fmt, "Failed to load private key"),
            PwpError::MissingProxyTargetUrlHost => write!(fmt, "Missing proxy target URL host"),
            PwpError::MissingProxyUrl => write!(fmt, "Missing proxy URL"),
            PwpError::MissingOrDuplicateProxyTargetHeader => {
                write!(fmt, "Missing or duplicate proxy target header")
            }
            PwpError::DuplicateProxyUrlHeader => {
                write!(fmt, "Duplicate proxy URL header")
            }
            PwpError::DirectModeRequiresExactlyOneTarget(count) => {
                write!(
                    fmt,
                    "Direct mode requires exactly one target, found {count}"
                )
            }
            PwpError::ProxmoxNodeStartTimedOut => write!(fmt, "Proxmox node start timed out"),
            PwpError::ProxmoxNodeBusy => write!(fmt, "Proxmox node is busy"),
            PwpError::DuplicateProxyAuthorizationHeader => {
                write!(fmt, "Duplicate authorization header")
            }
            PwpError::MissingBearerToken => write!(fmt, "Missing Bearer token"),
            PwpError::InvalidBearerToken => write!(fmt, "Invalid Bearer token"),
            PwpError::Forbidden => write!(fmt, "Forbidden"),
        }
    }
}

impl From<io::Error> for PwpError {
    fn from(error: io::Error) -> Self {
        PwpError::IO(Arc::new(error))
    }
}

impl From<serde_json::Error> for PwpError {
    fn from(error: serde_json::Error) -> Self {
        PwpError::SerdeJson(Arc::new(error))
    }
}

impl From<rustls_pki_types::pem::Error> for PwpError {
    fn from(error: rustls_pki_types::pem::Error) -> Self {
        PwpError::FailedToLoadRootCertificates(Arc::new(error))
    }
}

impl IntoResponse for PwpError {
    fn into_response(self) -> Response {
        warn!("Sending response after error: {self}");

        let mut response = match self {
            PwpError::DuplicateProxyTargetName(_)
            | PwpError::ConflictingSharedVmMaxIdleSecs(_)
            | PwpError::InvalidProxyTargetUrl(_)
            | PwpError::InvalidMacAddress(_)
            | PwpError::InvalidBroadcastAddress(_)
            | PwpError::MissingProxyTargetUrlHost
            | PwpError::MissingAuthenticationConfiguration
            | PwpError::InvalidAuthenticationConfiguration
            | PwpError::DirectModeRequiresExactlyOneTarget(_) => (
                StatusCode::UNPROCESSABLE_ENTITY,
                "Server is misconfigured".to_string(),
            ),
            PwpError::InvalidProxyTargetHeader(_) => (
                StatusCode::BAD_REQUEST,
                "Invalid proxy target header format, expected 'X-Proxy-Target: <proxy-target>'"
                    .to_string(),
            ),
            PwpError::InvalidProxyUrlHeader(_) => (
                StatusCode::BAD_REQUEST,
                "Invalid proxy URL header format, expected 'X-Proxy-URL: <proxy-url>'".to_string(),
            ),
            PwpError::InvalidHeaderUrl(_) => (
                StatusCode::BAD_REQUEST,
                "Invalid proxy URL header format, expected 'X-Proxy-URL: <proxy-url>'".to_string(),
            ),
            PwpError::MissingOrDuplicateProxyTargetHeader => (
                StatusCode::BAD_REQUEST,
                "Missing or duplicate 'X-Proxy-Target' header".to_string(),
            ),
            PwpError::DuplicateProxyUrlHeader => (
                StatusCode::BAD_REQUEST,
                "Duplicate 'X-Proxy-URL' header".to_string(),
            ),
            PwpError::MissingProxyTarget(_) => {
                (StatusCode::NOT_FOUND, "Proxy target not found".to_string())
            }
            PwpError::MissingProxyUrl => (StatusCode::NOT_FOUND, "Proxy URL not found".to_string()),
            PwpError::ProxmoxNodeStartTimedOut => (
                StatusCode::GATEWAY_TIMEOUT,
                "Proxmox node start timed out".to_string(),
            ),
            PwpError::ProxmoxVmStartTimedOut(_) => (
                StatusCode::GATEWAY_TIMEOUT,
                "Proxmox VM start timed out".to_string(),
            ),
            PwpError::ProxmoxNodeBusy => (
                StatusCode::SERVICE_UNAVAILABLE,
                "Proxmox node is busy".to_string(),
            ),
            PwpError::DuplicateProxyAuthorizationHeader => (
                StatusCode::BAD_REQUEST,
                "Duplicate 'Proxy-Authorization' header".to_string(),
            ),
            PwpError::MissingBearerToken | PwpError::InvalidBearerToken => (
                StatusCode::PROXY_AUTHENTICATION_REQUIRED,
                "Proxy authentication required".to_string(),
            ),
            PwpError::Forbidden => (StatusCode::FORBIDDEN, "Forbidden".to_string()),
            _ => (
                StatusCode::INTERNAL_SERVER_ERROR,
                "Internal server error".to_string(),
            ),
        }
        .into_response();

        match self {
            PwpError::MissingBearerToken => {
                response.headers_mut().insert(
                    header::PROXY_AUTHENTICATE,
                    HeaderValue::from_static("Bearer"),
                );
            }
            PwpError::InvalidBearerToken => {
                response.headers_mut().insert(
                    header::PROXY_AUTHENTICATE,
                    HeaderValue::from_static(r#"Bearer error="invalid_token""#),
                );
            }
            _ => {}
        };

        response
    }
}

/// Formats a [`reqwest::Error`] including its underlying cause chain.
///
/// `reqwest::Error`'s `Display` intentionally omits the root cause (e.g. DNS
/// failure, connection refused, TLS error, timeout), which makes log messages
/// unactionable, so the full error chain is appended.
fn format_reqwest_error(error: &reqwest::Error) -> String {
    let mut message = error.to_string();

    let mut source = std::error::Error::source(error);
    while let Some(error) = source {
        write!(message, ": {error}").expect("Writing to a String cannot fail");
        source = std::error::Error::source(error);
    }

    message
}

#[cfg(test)]
mod tests {
    use super::*;
    use googletest::prelude::*;

    async fn request_to_closed_port_error() -> reqwest::Error {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        drop(listener);

        reqwest::Client::new()
            .get(url.as_str())
            .send()
            .await
            .expect_err("Request to a closed port should fail")
    }

    #[tokio::test]
    async fn reqwest_error_includes_underlying_cause() -> Result<(), PwpError> {
        let error = request_to_closed_port_error().await;

        assert_that!(
            format_reqwest_error(&error),
            all![
                starts_with("error sending request for url"),
                contains_substring("refused").ignoring_ascii_case()
            ]
        );

        Ok(())
    }

    #[tokio::test]
    async fn proxmox_client_error_displays_underlying_cause() -> Result<(), PwpError> {
        let error = request_to_closed_port_error().await;

        assert_that!(
            PwpError::ProxmoxClientError(Arc::new(error)).to_string(),
            all![
                starts_with("Proxmox client error: error sending request for url"),
                contains_substring("refused").ignoring_ascii_case()
            ]
        );

        Ok(())
    }

    #[test]
    fn missing_bearer_token_response_includes_proxy_authenticate_header() {
        let response = PwpError::MissingBearerToken.into_response();

        assert_that!(
            response.status(),
            eq(StatusCode::PROXY_AUTHENTICATION_REQUIRED)
        );
        assert_that!(
            response.headers().get(header::PROXY_AUTHENTICATE),
            some(eq(&HeaderValue::from_static("Bearer")))
        );
    }

    #[test]
    fn invalid_bearer_token_response_includes_proxy_authenticate_invalid_token_error() {
        let response = PwpError::InvalidBearerToken.into_response();

        assert_that!(
            response.status(),
            eq(StatusCode::PROXY_AUTHENTICATION_REQUIRED)
        );
        assert_that!(
            response.headers().get(header::PROXY_AUTHENTICATE),
            some(eq(&HeaderValue::from_static(
                r#"Bearer error="invalid_token""#
            )))
        );
    }

    #[test]
    fn non_auth_failure_responses_omit_proxy_authenticate_header() {
        let response = PwpError::Forbidden.into_response();

        assert_that!(response.status(), eq(StatusCode::FORBIDDEN));
        assert_that!(response.headers().get(header::PROXY_AUTHENTICATE), none());
    }
}
