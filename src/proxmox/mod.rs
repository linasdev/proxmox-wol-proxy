use crate::error::PwpError;
use crate::proxmox::certificate_verifier::PwpProxmoxCertificateVerifier;
use crate::proxmox::settings::PwpProxmoxSettings;
use axum::http::{HeaderMap, HeaderValue, header};
use log::info;
use macaddr::MacAddr;
use reqwest::Client;
use rustls::ClientConfig;
use serde_json::Value;
use std::net::IpAddr;
use std::str::FromStr;
use std::sync::Arc;
use tokio::net::UdpSocket;
use tokio::time::Duration;

pub mod certificate_verifier;
pub mod settings;

#[derive(Debug, Clone)]
pub struct PwpTaskStatus {
    pub status: String,
    pub exitstatus: Option<String>,
}

pub struct PwpProxmoxNode {
    node_name: String,
    mac_address: MacAddr,
    broadcast_address: IpAddr,
    base_url: String,
    proxmox_client: Client,
}

impl PwpProxmoxNode {
    pub fn new(settings: PwpProxmoxSettings) -> Result<Self, PwpError> {
        let node_name = settings.node_name;

        info!("Creating Proxmox node with name: {node_name}");

        let mac_address = MacAddr::from_str(settings.mac_address.as_str())
            .map_err(PwpError::InvalidMacAddress)?;
        let broadcast_address = IpAddr::from_str(settings.broadcast_address.as_str())
            .map_err(PwpError::InvalidBroadcastAddress)?;

        info!(
            "Will send Wake-on-Lan(s) to MAC address '{mac_address}' on broadcast address '{broadcast_address}'"
        );

        let base_url = settings.base_url;
        let authorization_header_value = HeaderValue::from_str(
            format!(
                "PVEAPIToken={}={}",
                settings.token_id, settings.token_secret
            )
            .as_str(),
        )
        .map_err(|_| PwpError::InvalidProxmoxAuthorizationHeader)?;

        let proxy_target_client_config =
            if let Some(certificate_fingerprint) = settings.certificate_fingerprint.as_ref() {
                let client_config = ClientConfig::builder_with_provider(Arc::new(
                    rustls::crypto::aws_lc_rs::default_provider(),
                ))
                .with_safe_default_protocol_versions()
                .map_err(|error| PwpError::FailedToConfigureTlsClient(Arc::new(error)))?
                .dangerous()
                .with_custom_certificate_verifier(PwpProxmoxCertificateVerifier::new(
                    certificate_fingerprint,
                )?)
                .with_no_client_auth();

                Some(Arc::new(client_config))
            } else {
                None
            };

        let mut proxmox_client_builder = Client::builder()
            .default_headers(HeaderMap::from_iter([(
                header::AUTHORIZATION,
                authorization_header_value,
            )]))
            .connect_timeout(Duration::from_millis(settings.connect_timeout_ms))
            .timeout(Duration::from_millis(settings.timeout_ms));

        if let Some(proxy_target_client_config) = proxy_target_client_config {
            proxmox_client_builder =
                proxmox_client_builder.use_preconfigured_tls(proxy_target_client_config);
        }

        let proxmox_client = proxmox_client_builder
            .build()
            .map_err(Arc::new)
            .map_err(PwpError::ProxmoxClientError)?;

        info!("Created Proxmox client with base URL: {base_url}");

        Ok(Self {
            node_name,
            mac_address,
            broadcast_address,
            base_url,
            proxmox_client,
        })
    }

    pub async fn get_running_vm_ids(&self) -> Result<Option<Vec<u32>>, PwpError> {
        info!("Querying Proxmox node for running VMs");

        let request = self.proxmox_client.get(format!(
            "{}/api2/json/cluster/resources?type=vm",
            self.base_url
        ));

        match request.send().await {
            Ok(response) if response.status().is_success() => {
                let body = response
                    .text()
                    .await
                    .map_err(Arc::new)
                    .map_err(PwpError::ProxmoxClientError)?;
                let body_value: Value = serde_json::from_str(body.as_str())?;

                if let Some(data) = body_value.get("data")
                    && let Some(vms) = data.as_array()
                {
                    let running_vm_ids = vms
                        .iter()
                        .filter_map(|vm| {
                            vm.get("status").and_then(Value::as_str).and_then(|status| {
                                if status == "running" {
                                    vm.get("id")
                                        .and_then(Value::as_str)
                                        .and_then(|running_vm_id| {
                                            running_vm_id.strip_prefix("qemu/")
                                        })
                                        .and_then(|running_vm_id| running_vm_id.parse::<u32>().ok())
                                } else {
                                    None
                                }
                            })
                        })
                        .collect();

                    Ok(Some(running_vm_ids))
                } else {
                    Err(PwpError::InvalidProxmoxResponse(body))
                }
            }
            Ok(response) => {
                let response = response
                    .error_for_status()
                    .map_err(Arc::new)
                    .map_err(PwpError::ProxmoxClientError)?;
                Err(PwpError::NonSuccessProxmoxResponse(
                    response.status(),
                    response.text().await.ok(),
                ))
            }
            Err(error) if error.is_connect() || error.is_timeout() => Ok(None),
            Err(error) => Err(PwpError::ProxmoxClientError(Arc::new(error))),
        }
    }

    pub async fn start_vm(&self, vm_id: u32) -> Result<(), PwpError> {
        info!("Starting VM: {vm_id}");

        self.proxmox_client
            .post(format!(
                "{}/api2/json/nodes/{}/qemu/{vm_id}/status/start",
                self.base_url, self.node_name
            ))
            .form(&())
            .send()
            .await
            .map_err(Arc::new)
            .map_err(PwpError::ProxmoxClientError)?
            .error_for_status()
            .map_err(Arc::new)
            .map_err(PwpError::ProxmoxClientError)?;

        Ok(())
    }

    pub async fn shutdown_vm(&self, vm_id: u32) -> Result<String, PwpError> {
        info!("Shutting down VM: {vm_id}");

        let response = self
            .proxmox_client
            .post(format!(
                "{}/api2/json/nodes/{}/qemu/{vm_id}/status/shutdown",
                self.base_url, self.node_name
            ))
            .form(&())
            .send()
            .await
            .map_err(Arc::new)
            .map_err(PwpError::ProxmoxClientError)?;

        let response = response
            .error_for_status()
            .map_err(Arc::new)
            .map_err(PwpError::ProxmoxClientError)?;

        let body = response
            .text()
            .await
            .map_err(Arc::new)
            .map_err(PwpError::ProxmoxClientError)?;
        let body_value: Value = serde_json::from_str(body.as_str())?;

        let upid = body_value
            .get("data")
            .and_then(Value::as_str)
            .ok_or_else(|| PwpError::InvalidProxmoxResponse(body.clone()))?;

        Ok(upid.to_string())
    }

    pub async fn get_task_status(&self, upid: &str) -> Result<Option<PwpTaskStatus>, PwpError> {
        info!("Querying Proxmox node for task status: {upid}");

        let request = self.proxmox_client.get(format!(
            "{}/api2/json/nodes/{}/tasks/{}/status",
            self.base_url, self.node_name, upid
        ));

        match request.send().await {
            Ok(response) if response.status().is_success() => {
                let body = response
                    .text()
                    .await
                    .map_err(Arc::new)
                    .map_err(PwpError::ProxmoxClientError)?;
                let body_value: Value = serde_json::from_str(body.as_str())?;

                let data = body_value
                    .get("data")
                    .and_then(Value::as_object)
                    .ok_or_else(|| PwpError::InvalidProxmoxResponse(body.clone()))?;

                let status = data
                    .get("status")
                    .and_then(Value::as_str)
                    .ok_or_else(|| PwpError::InvalidProxmoxResponse(body.clone()))?;

                Ok(Some(PwpTaskStatus {
                    status: status.to_string(),
                    exitstatus: data
                        .get("exitstatus")
                        .and_then(Value::as_str)
                        .map(str::to_string),
                }))
            }
            Ok(response) => {
                let response = response
                    .error_for_status()
                    .map_err(Arc::new)
                    .map_err(PwpError::ProxmoxClientError)?;
                Err(PwpError::NonSuccessProxmoxResponse(
                    response.status(),
                    response.text().await.ok(),
                ))
            }
            Err(error) if error.is_connect() || error.is_timeout() => Ok(None),
            Err(error) => Err(PwpError::ProxmoxClientError(Arc::new(error))),
        }
    }

    pub async fn shutdown(&self) -> Result<(), PwpError> {
        info!("Shutting down the Proxmox node");

        self.proxmox_client
            .post(format!(
                "{}/api2/json/nodes/{}/status",
                self.base_url, self.node_name
            ))
            .form(&[("command", "shutdown")])
            .send()
            .await
            .map_err(Arc::new)
            .map_err(PwpError::ProxmoxClientError)?;

        Ok(())
    }

    pub async fn ping_vm_guest_agent(&self, vm_id: u32) -> Result<bool, PwpError> {
        info!("Pinging VM '{vm_id}' guest agent");

        let request = self
            .proxmox_client
            .post(format!(
                "{}/api2/json/nodes/{}/qemu/{vm_id}/agent/ping",
                self.base_url, self.node_name
            ))
            .form(&());

        match request.send().await {
            Ok(response) if response.status().is_success() => Ok(true),
            Ok(response) if response.status().as_u16() == 500 => {
                let body = response
                    .text()
                    .await
                    .map_err(Arc::new)
                    .map_err(PwpError::ProxmoxClientError)?;
                let body_value: Value = serde_json::from_str(body.as_str())?;

                body_value
                    .get("message")
                    .and_then(Value::as_str)
                    .and_then(|message| match message.trim() {
                        message if message == format!("VM {vm_id} is not running") => Some(false),
                        "QEMU guest agent is not running" => Some(false),
                        _ => None,
                    })
                    .ok_or(PwpError::InvalidProxmoxResponse(body))
            }
            Ok(response) => {
                let response = response
                    .error_for_status()
                    .map_err(Arc::new)
                    .map_err(PwpError::ProxmoxClientError)?;
                Err(PwpError::NonSuccessProxmoxResponse(
                    response.status(),
                    response.text().await.ok(),
                ))
            }
            Err(error) => Err(PwpError::ProxmoxClientError(Arc::new(error))),
        }
    }

    pub async fn send_wake_on_lan(&self) -> Result<(), PwpError> {
        info!("Sending Wake-on-LAN packet");

        let wol_packet = {
            let mut wol_packet = [0u8; 102];
            wol_packet[0..6].copy_from_slice(&[0xff; 6]);

            for i in 0..16 {
                let start_index = 6 + (6 * i);
                wol_packet[start_index..start_index + 6]
                    .copy_from_slice(self.mac_address.as_bytes());
            }

            wol_packet
        };

        let udp_socket = UdpSocket::bind("0.0.0.0:0").await?;
        udp_socket.set_broadcast(true)?;
        udp_socket
            .send_to(&wol_packet, (self.broadcast_address, 9))
            .await?;

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test::{TestContext, initialize_test_context};
    use googletest::prelude::*;
    use mockito::Matcher;
    use serde_json::json;

    async fn context() -> Result<TestContext, PwpError> {
        initialize_test_context("", "", &[("vm1", 1, "")]).await
    }

    #[tokio::test]
    async fn new_rejects_invalid_mac_address() -> Result<(), PwpError> {
        let ctx = initialize_test_context("", "mac-address = \"nope\"", &[("vm1", 1, "")]).await?;

        assert_that!(
            ctx.node().map(|_| ()),
            err(matches_pattern!(PwpError::InvalidMacAddress(_)))
        );

        Ok(())
    }

    #[tokio::test]
    async fn new_rejects_invalid_broadcast_address() -> Result<(), PwpError> {
        let ctx =
            initialize_test_context("", "broadcast-address = \"nope\"", &[("vm1", 1, "")]).await?;

        assert_that!(
            ctx.node().map(|_| ()),
            err(matches_pattern!(PwpError::InvalidBroadcastAddress(_)))
        );

        Ok(())
    }

    #[tokio::test]
    async fn new_rejects_invalid_authorization_header() -> Result<(), PwpError> {
        let ctx = initialize_test_context("", "token-secret = \"bad\\nsecret\"", &[("vm1", 1, "")])
            .await?;

        assert_that!(
            ctx.node().map(|_| ()),
            err(matches_pattern!(
                PwpError::InvalidProxmoxAuthorizationHeader
            ))
        );

        Ok(())
    }

    #[tokio::test]
    async fn get_running_vm_ids_returns_only_running_qemu_vms() -> Result<(), PwpError> {
        let mut ctx = context().await?;
        let body = json!({"data": [
            {"id": "qemu/101", "status": "running"},
            {"id": "qemu/102", "status": "stopped"},
            {"id": "lxc/103", "status": "running"},
            {"id": "qemu/notanumber", "status": "running"},
            {"id": "qemu/104", "status": "running"},
            {"id": "qemu/105"},
        ]});
        ctx.mock_running_vms_response(200, body.to_string()).await;

        let result = ctx.node()?.get_running_vm_ids().await;

        assert_that!(result, ok(some(elements_are![eq(&101), eq(&104)])));

        Ok(())
    }

    #[tokio::test]
    async fn get_running_vm_ids_returns_empty_when_no_vms() -> Result<(), PwpError> {
        let mut ctx = context().await?;
        ctx.mock_running_vms(&[]).await;

        let result = ctx.node()?.get_running_vm_ids().await;

        assert_that!(result, ok(some(is_empty())));

        Ok(())
    }

    #[tokio::test]
    async fn get_running_vm_ids_sends_api_token_authorization() -> Result<(), PwpError> {
        let mut ctx = context().await?;
        ctx.mock_running_vms(&[]).await;

        // The running VMs mock only matches requests with the expected header
        let result = ctx.node()?.get_running_vm_ids().await;

        assert_that!(result, ok(some(anything())));

        Ok(())
    }

    #[tokio::test]
    async fn get_running_vm_ids_returns_none_when_unreachable() -> Result<(), PwpError> {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base_url = format!("http://{}", listener.local_addr().unwrap());
        drop(listener);

        let ctx =
            initialize_test_context("", &format!("base-url = \"{base_url}\""), &[("vm1", 1, "")])
                .await?;

        let result = ctx.node()?.get_running_vm_ids().await;

        assert_that!(result, ok(none()));

        Ok(())
    }

    #[tokio::test]
    async fn get_running_vm_ids_rejects_body_without_data() -> Result<(), PwpError> {
        let mut ctx = context().await?;
        ctx.mock_running_vms_response(200, json!({"nope": 1}).to_string())
            .await;

        let result = ctx.node()?.get_running_vm_ids().await;

        assert_that!(
            result,
            err(matches_pattern!(PwpError::InvalidProxmoxResponse(_)))
        );

        Ok(())
    }

    #[tokio::test]
    async fn get_running_vm_ids_rejects_invalid_json() -> Result<(), PwpError> {
        let mut ctx = context().await?;
        ctx.mock_running_vms_response(200, "not json".to_string())
            .await;

        let result = ctx.node()?.get_running_vm_ids().await;

        assert_that!(result, err(matches_pattern!(PwpError::SerdeJson(_))));

        Ok(())
    }

    #[tokio::test]
    async fn get_running_vm_ids_errors_on_server_error() -> Result<(), PwpError> {
        let mut ctx = context().await?;
        ctx.mock_running_vms_response(500, String::new()).await;

        let result = ctx.node()?.get_running_vm_ids().await;

        assert_that!(
            result,
            err(matches_pattern!(PwpError::ProxmoxClientError(_)))
        );

        Ok(())
    }

    #[tokio::test]
    async fn start_vm_posts_to_start_endpoint() -> Result<(), PwpError> {
        let mut ctx = context().await?;
        let mock = ctx
            .server
            .mock("POST", "/api2/json/nodes/node/qemu/101/status/start")
            .with_body("{}")
            .expect(1)
            .create_async()
            .await;

        let result = ctx.node()?.start_vm(101).await;

        assert_that!(result, ok(anything()));
        mock.assert_async().await;

        Ok(())
    }

    #[tokio::test]
    async fn start_vm_errors_on_failure_status() -> Result<(), PwpError> {
        let mut ctx = context().await?;
        ctx.server
            .mock("POST", "/api2/json/nodes/node/qemu/101/status/start")
            .with_status(500)
            .create_async()
            .await;

        let result = ctx.node()?.start_vm(101).await;

        assert_that!(
            result,
            err(matches_pattern!(PwpError::ProxmoxClientError(_)))
        );

        Ok(())
    }

    #[tokio::test]
    async fn shutdown_vm_posts_to_shutdown_endpoint_and_returns_upid() -> Result<(), PwpError> {
        let mut ctx = context().await?;
        let mock = ctx
            .server
            .mock("POST", "/api2/json/nodes/node/qemu/101/status/shutdown")
            .with_body("{}")
            .with_status(200)
            .with_body(r#"{"data": "UPID:node:00001234:00001234:00000000:qemu:101:shutdown:admin@pam:", "status": "success"}"#)
            .expect(1)
            .create_async()
            .await;

        let result = ctx.node()?.shutdown_vm(101).await;

        assert_that!(
            result,
            ok(eq(
                "UPID:node:00001234:00001234:00000000:qemu:101:shutdown:admin@pam:"
            ))
        );
        mock.assert_async().await;

        Ok(())
    }

    #[tokio::test]
    async fn shutdown_vm_rejects_response_without_upid() -> Result<(), PwpError> {
        let mut ctx = context().await?;
        ctx.server
            .mock("POST", "/api2/json/nodes/node/qemu/101/status/shutdown")
            .with_status(200)
            .with_body(r#"{"status": "success"}"#)
            .expect(1)
            .create_async()
            .await;

        let result = ctx.node()?.shutdown_vm(101).await;

        assert_that!(
            result,
            err(matches_pattern!(PwpError::InvalidProxmoxResponse(_)))
        );

        Ok(())
    }

    #[tokio::test]
    async fn get_task_status_parses_status_and_exitstatus() -> Result<(), PwpError> {
        let mut ctx = context().await?;
        let upid = "UPID:node:00001234:00001234:00000000:qemu:101:shutdown:admin@pam:";
        let mock = ctx
            .server
            .mock("GET", "/api2/json/nodes/node/tasks/UPID:node:00001234:00001234:00000000:qemu:101:shutdown:admin@pam:/status")
            .with_status(200)
            .with_body(r#"{"data": {"upid": "UPID:node:00001234:00001234:00000000:qemu:101:shutdown:admin@pam:", "status": "stopped", "exitstatus": "OK"}, "status": "success"}"#)
            .expect(1)
            .create_async()
            .await;

        let result = ctx.node()?.get_task_status(upid).await;

        let task_status = result?.expect("expected task status");
        assert_that!(task_status.status, eq("stopped"));
        assert_that!(task_status.exitstatus.as_deref(), eq(Some("OK")));
        mock.assert_async().await;

        Ok(())
    }

    #[tokio::test]
    async fn get_task_status_rejects_invalid_body() -> Result<(), PwpError> {
        let mut ctx = context().await?;
        ctx.server
            .mock("GET", "/api2/json/nodes/node/tasks/UPID:node:00001234:00001234:00000000:qemu:101:shutdown:admin@pam:/status")
            .with_status(200)
            .with_body(r#"{"data": "not-an-object"}"#)
            .expect(1)
            .create_async()
            .await;

        let result = ctx
            .node()?
            .get_task_status("UPID:node:00001234:00001234:00000000:qemu:101:shutdown:admin@pam:")
            .await;

        assert_that!(
            result,
            err(matches_pattern!(PwpError::InvalidProxmoxResponse(_)))
        );

        Ok(())
    }

    #[tokio::test]
    async fn shutdown_vm_errors_on_failure_status() -> Result<(), PwpError> {
        let mut ctx = context().await?;
        ctx.server
            .mock("POST", "/api2/json/nodes/node/qemu/101/status/shutdown")
            .with_status(403)
            .create_async()
            .await;

        let result = ctx.node()?.shutdown_vm(101).await;

        assert_that!(
            result,
            err(matches_pattern!(PwpError::ProxmoxClientError(_)))
        );

        Ok(())
    }

    #[tokio::test]
    async fn shutdown_posts_shutdown_command_to_node_status() -> Result<(), PwpError> {
        let mut ctx = context().await?;
        let mock = ctx
            .server
            .mock("POST", "/api2/json/nodes/node/status")
            .match_body(Matcher::UrlEncoded("command".into(), "shutdown".into()))
            .with_body("{}")
            .expect(1)
            .create_async()
            .await;

        let result = ctx.node()?.shutdown().await;

        assert_that!(result, ok(anything()));
        mock.assert_async().await;

        Ok(())
    }

    #[tokio::test]
    async fn ping_vm_guest_agent_returns_true_on_success() -> Result<(), PwpError> {
        let mut ctx = context().await?;
        ctx.server
            .mock("POST", "/api2/json/nodes/node/qemu/101/agent/ping")
            .with_body("{}")
            .create_async()
            .await;

        let result = ctx.node()?.ping_vm_guest_agent(101).await;

        assert_that!(result, ok(is_true()));

        Ok(())
    }

    #[tokio::test]
    async fn ping_vm_guest_agent_returns_false_when_vm_not_running() -> Result<(), PwpError> {
        let mut ctx = context().await?;
        ctx.server
            .mock("POST", "/api2/json/nodes/node/qemu/101/agent/ping")
            .with_status(500)
            .with_body(json!({"message": "VM 101 is not running\n"}).to_string())
            .create_async()
            .await;

        let result = ctx.node()?.ping_vm_guest_agent(101).await;

        assert_that!(result, ok(is_false()));

        Ok(())
    }

    #[tokio::test]
    async fn ping_vm_guest_agent_returns_false_when_agent_not_running() -> Result<(), PwpError> {
        let mut ctx = context().await?;
        ctx.server
            .mock("POST", "/api2/json/nodes/node/qemu/101/agent/ping")
            .with_status(500)
            .with_body(json!({"message": "QEMU guest agent is not running"}).to_string())
            .create_async()
            .await;

        let result = ctx.node()?.ping_vm_guest_agent(101).await;

        assert_that!(result, ok(is_false()));

        Ok(())
    }

    #[tokio::test]
    async fn ping_vm_guest_agent_rejects_other_500_messages() -> Result<(), PwpError> {
        let mut ctx = context().await?;
        ctx.server
            .mock("POST", "/api2/json/nodes/node/qemu/101/agent/ping")
            .with_status(500)
            .with_body(json!({"message": "VM 102 is not running"}).to_string())
            .create_async()
            .await;

        let result = ctx.node()?.ping_vm_guest_agent(101).await;

        assert_that!(
            result,
            err(matches_pattern!(PwpError::InvalidProxmoxResponse(_)))
        );

        Ok(())
    }

    #[tokio::test]
    async fn ping_vm_guest_agent_errors_on_other_failure_status() -> Result<(), PwpError> {
        let mut ctx = context().await?;
        ctx.server
            .mock("POST", "/api2/json/nodes/node/qemu/101/agent/ping")
            .with_status(403)
            .create_async()
            .await;

        let result = ctx.node()?.ping_vm_guest_agent(101).await;

        assert_that!(
            result,
            err(matches_pattern!(PwpError::ProxmoxClientError(_)))
        );

        Ok(())
    }
}
