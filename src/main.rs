use crate::authentication::PwpRootAuthenticator;
use crate::error::PwpError;
use crate::manager::PwpManager;
use crate::settings::PwpSettings;
use axum::Router;
use axum_server::tls_rustls::RustlsConfig;
use log::info;
use reqwest::Client;
use rustls::{ClientConfig, RootCertStore};
use rustls_pki_types::{CertificateDer, pem::PemObject};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::str::FromStr;
use std::sync::Arc;
use tokio::select;
use tokio::signal;
use tokio::task::spawn_blocking;
use tokio::time::Duration;
use tokio_util::sync::CancellationToken;

pub mod atomic_unsigned_second_instant;
pub mod authentication;
pub mod error;
pub mod manager;
pub mod proxmox;
pub mod service;
pub mod settings;
pub mod target;

#[cfg(test)]
mod test;

#[derive(Clone)]
pub struct PwpState {
    pub proxy_target_client: Client,
    pub root_authenticator: Arc<PwpRootAuthenticator>,
    pub manager: Arc<PwpManager>,
}

#[tokio::main]
async fn main() -> Result<(), PwpError> {
    env_logger::init();

    let settings: PwpSettings = config::Config::builder()
        .add_source(config::File::with_name("pwp.toml"))
        .add_source(environment_source())
        .build()
        .map_err(Arc::new)
        .map_err(PwpError::Config)?
        .try_deserialize()
        .map_err(Arc::new)
        .map_err(PwpError::Config)?;

    info!(
        "Config loaded, starting Proxmox WoL proxy v{}",
        env!("CARGO_PKG_VERSION")
    );

    let cancellation_token = CancellationToken::new();
    let root_authenticator = PwpRootAuthenticator::new(settings.authentication.clone())?;
    let manager = PwpManager::new(settings.clone()).await?;
    let vm_shutdown_handler_join_handle = tokio::spawn({
        let manager = manager.clone();
        let cancellation_token = cancellation_token.clone();
        async move {
            select! {
                _ = manager.handle_vm_shutdowns() => {},
                _ = cancellation_token.cancelled() => info!("Stopping VM shutdown handler"),
            }
        }
    });

    let active_vm_refresh_handler_join_handle = tokio::spawn({
        let manager = manager.clone();
        let cancellation_token = cancellation_token.clone();
        async move {
            select! {
                _ = manager.handle_active_vm_refreshes() => {},
                _ = cancellation_token.cancelled() => info!("Stopping active VM refresh handler"),
            }
        }
    });

    let proxy_target_client = {
        let proxy_target_client_config =
            if let Some(root_certificate_path) = settings.client.tls_root_certificate_path {
                let root_certificate_store =
                    spawn_blocking(move || load_root_certificate_store(&root_certificate_path))
                        .await
                        .expect("Failed to spawn blocking task")?;

                let client_config = ClientConfig::builder_with_provider(Arc::new(
                    rustls::crypto::aws_lc_rs::default_provider(),
                ))
                .with_safe_default_protocol_versions()
                .map_err(|error| PwpError::FailedToConfigureTlsClient(Arc::new(error)))?
                .with_root_certificates(root_certificate_store)
                .with_no_client_auth();

                Some(client_config)
            } else {
                None
            };

        let mut proxy_target_client_builder = Client::builder();

        if let Some(client_config) = proxy_target_client_config {
            proxy_target_client_builder =
                proxy_target_client_builder.use_preconfigured_tls(client_config);
        }

        // A timeout of 0 means "no timeout", so only apply non-zero values.
        if settings.client.proxy_client_connect_timeout_ms > 0 {
            proxy_target_client_builder = proxy_target_client_builder.connect_timeout(
                Duration::from_millis(settings.client.proxy_client_connect_timeout_ms),
            );
        }

        if settings.client.proxy_client_timeout_ms > 0 {
            proxy_target_client_builder = proxy_target_client_builder.timeout(
                Duration::from_millis(settings.client.proxy_client_timeout_ms),
            );
        }

        proxy_target_client_builder
            .build()
            .map_err(Arc::new)
            .map_err(PwpError::ProxyClientError)?
    };

    let server_handle = axum_server::Handle::new();
    let shutdown_handle = server_handle.clone();
    let grace_period_sec = settings.server.shutdown_grace_period_sec;
    let shutdown_task = tokio::spawn(async move {
        shutdown_signal().await;
        info!("Shutdown signal received, draining connections");
        shutdown_handle.graceful_shutdown(Some(Duration::from_secs(grace_period_sec)));
    });

    let server_future = async move {
        let app = Router::new()
            .fallback(service::handle_request)
            .with_state(PwpState {
                proxy_target_client,
                root_authenticator,
                manager,
            });
        let address = SocketAddr::from_str(
            format!(
                "{}:{}",
                settings.server.listen_address, settings.server.listen_port
            )
            .as_str(),
        )
        .map_err(PwpError::InvalidListenAddress)?;

        match (
            settings.server.tls_certificate_chain_path,
            settings.server.tls_private_key_path,
        ) {
            (Some(tls_certificate_chain_path), Some(tls_private_key_path)) => {
                let tls_config = RustlsConfig::from_pem_chain_file(
                    tls_certificate_chain_path,
                    tls_private_key_path,
                )
                .await?;

                axum_server::bind_rustls(address, tls_config)
                    .handle(server_handle)
                    .serve(app.into_make_service_with_connect_info::<SocketAddr>())
                    .await?
            }
            (None, None) => {
                axum_server::bind(address)
                    .handle(server_handle)
                    .serve(app.into_make_service_with_connect_info::<SocketAddr>())
                    .await?
            }
            _ => return Err(PwpError::IncompleteServerTlsDetails),
        }

        Ok(())
    };

    let server_result = server_future.await;
    shutdown_task.abort();
    cancellation_token.cancel();
    server_result?;

    vm_shutdown_handler_join_handle
        .await
        .expect("Failed to join with VM shutdown handler task");
    active_vm_refresh_handler_join_handle
        .await
        .expect("Failed to join with active VM refresh handler task");

    Ok(())
}

/// Waits for SIGINT or SIGTERM.
async fn shutdown_signal() {
    let ctrl_c = async {
        signal::ctrl_c()
            .await
            .expect("Failed to install Ctrl+C handler");
    };

    #[cfg(unix)]
    let terminate = async {
        signal::unix::signal(signal::unix::SignalKind::terminate())
            .expect("Failed to install SIGTERM handler")
            .recv()
            .await;
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
}

fn load_root_certificate_store(path: &PathBuf) -> Result<RootCertStore, PwpError> {
    let root_certificates = CertificateDer::pem_file_iter(path)?.collect::<Result<Vec<_>, _>>()?;

    let mut root_certificate_store = RootCertStore::empty();
    root_certificate_store.add_parsable_certificates(root_certificates);

    Ok(root_certificate_store)
}

/// Builds the environment variable override source for the configuration.
///
/// Variables prefixed with `PWP` override values from the configuration
/// file. Double underscores (`__`) separate nested configuration sections,
/// and underscores within a segment are converted to kebab-case to match
/// serde's `rename_all = "kebab-case"`. For example, `PWP_SERVER__LISTEN_PORT`
/// overrides `server.listen-port`.
fn environment_source() -> config::Environment {
    config::Environment::with_prefix("PWP")
        .separator("__")
        .prefix_separator("_")
        .convert_case(config::Case::Kebab)
}
