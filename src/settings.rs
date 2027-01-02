use crate::authentication::settings::PwpAuthenticationSettings;
use crate::manager::settings::PwpManagerSettings;
use crate::proxmox::settings::PwpProxmoxSettings;
use crate::target::settings::PwpTargetSettings;
use serde::Deserialize;
use std::path::PathBuf;

#[derive(Deserialize, Debug, Clone)]
#[serde(rename_all = "kebab-case")]
pub struct PwpSettings {
    #[serde(default)]
    pub server: PwpServerSettings,

    #[serde(default)]
    pub client: PwpClientSettings,

    #[serde(default)]
    pub authentication: Option<PwpAuthenticationSettings>,

    #[serde(default)]
    pub manager: PwpManagerSettings,

    pub proxmox: PwpProxmoxSettings,
    pub targets: Vec<PwpTargetSettings>,
}

#[derive(Deserialize, Debug, Clone)]
#[serde(rename_all = "kebab-case")]
pub struct PwpServerSettings {
    #[serde(default = "default_listen_address")]
    pub listen_address: String,

    #[serde(default = "default_listen_port")]
    pub listen_port: u16,

    #[serde(default = "default_shutdown_grace_period_sec")]
    pub shutdown_grace_period_sec: u64,

    #[serde(default)]
    pub tls_certificate_chain_path: Option<PathBuf>,

    #[serde(default)]
    pub tls_private_key_path: Option<PathBuf>,
}

impl Default for PwpServerSettings {
    fn default() -> Self {
        Self {
            listen_address: default_listen_address(),
            listen_port: default_listen_port(),
            shutdown_grace_period_sec: default_shutdown_grace_period_sec(),
            tls_certificate_chain_path: None,
            tls_private_key_path: None,
        }
    }
}

#[derive(Deserialize, Debug, Clone)]
#[serde(rename_all = "kebab-case")]
pub struct PwpClientSettings {
    #[serde(default)]
    pub tls_root_certificate_path: Option<PathBuf>,

    /// Connection (TCP connect phase) timeout in milliseconds for proxied
    /// requests. 0 means no timeout.
    #[serde(default = "default_proxy_client_connect_timeout_ms")]
    pub proxy_client_connect_timeout_ms: u64,

    /// Total request timeout in milliseconds for proxied requests, measured
    /// from when the request starts connecting until the response body has
    /// finished. 0 means no timeout.
    #[serde(default = "default_proxy_client_timeout_ms")]
    pub proxy_client_timeout_ms: u64,
}

impl Default for PwpClientSettings {
    fn default() -> Self {
        Self {
            tls_root_certificate_path: None,
            proxy_client_connect_timeout_ms: default_proxy_client_connect_timeout_ms(),
            proxy_client_timeout_ms: default_proxy_client_timeout_ms(),
        }
    }
}

fn default_listen_address() -> String {
    "127.0.0.1".to_string()
}

fn default_listen_port() -> u16 {
    8080
}

fn default_shutdown_grace_period_sec() -> u64 {
    30
}

fn default_proxy_client_connect_timeout_ms() -> u64 {
    5000
}

fn default_proxy_client_timeout_ms() -> u64 {
    300_000
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::authentication::settings::{
        PwpAuthenticationMethod, PwpStaticTokenAuthenticationSettings,
    };
    use config::{Config, FileFormat};
    use googletest::prelude::*;

    const MINIMAL: &str = r#"
        [proxmox]
        mac-address = "10:ff:e0:8c:69:3c"
        broadcast-address = "10.10.255.255"
        node-name = "node"
        base-url = "https://node:8006"
        token-id = "id"
        token-secret = "secret"

        [[targets]]
        name = "vm1"
        vm-id = 101
    "#;

    fn parse(toml: &str) -> Result<PwpSettings, config::ConfigError> {
        Config::builder()
            .add_source(config::File::from_str(toml, FileFormat::Toml))
            .build()?
            .try_deserialize()
    }

    #[gtest]
    fn minimal_config_uses_defaults() {
        let settings = parse(MINIMAL).unwrap();

        assert_that!(settings.server.listen_address, eq("127.0.0.1"));
        assert_that!(settings.server.listen_port, eq(8080));
        assert_that!(settings.server.shutdown_grace_period_sec, eq(30));
        assert_that!(settings.client.tls_root_certificate_path, none());
        assert_that!(settings.client.proxy_client_connect_timeout_ms, eq(5000));
        assert_that!(settings.client.proxy_client_timeout_ms, eq(300_000));
        assert_that!(settings.authentication, none());

        let manager = &settings.manager;
        assert_that!(manager.direct_mode, is_false());
        assert_that!(manager.trusted_proxy_addresses, none());
        assert_that!(manager.mutually_exclusive_vm_ids, is_empty());
        assert_that!(
            manager.treat_non_managed_vms_as_mutually_exclusive,
            is_true()
        );
        assert_that!(
            manager.prevent_shutdown_when_non_managed_vms_active,
            is_true()
        );
        assert_that!(manager.max_idle_secs, eq(300));
        assert_that!(manager.reachability_check_delay_ms, eq(500));
        assert_that!(manager.guest_agent_ping_delay_ms, eq(1000));
        assert_that!(manager.vm_start_timeout_secs, eq(30));
        assert_that!(manager.wake_on_lan_every_secs, eq(30));
        assert_that!(manager.wake_on_lan_attempts, eq(3));
        assert_that!(manager.active_vm_refresh_every_secs, eq(60));
        assert_that!(manager.active_vm_refresh_timeout_secs, eq(300));

        assert_that!(settings.proxmox.connect_timeout_ms, eq(1000));
        assert_that!(settings.proxmox.timeout_ms, eq(5000));
        assert_that!(settings.proxmox.certificate_fingerprint, none());

        let target = &settings.targets[0];
        assert_that!(target.name, eq("vm1"));
        assert_that!(target.vm_id, eq(101));
        assert_that!(target.default_url, none());
        assert_that!(target.max_idle_secs, none());
        assert_that!(target.should_proxy, is_true());
        assert_that!(target.preserve_host_header, is_false());
    }

    #[gtest]
    fn parses_nested_mutually_exclusive_vm_ids() {
        let toml = MINIMAL.replace(
            "[proxmox]",
            "[manager]\nmutually-exclusive-vm-ids = [[101, 102], [103, 104, 105]]\n\n[proxmox]",
        );
        let settings = parse(&toml).unwrap();

        assert_that!(
            settings.manager.mutually_exclusive_vm_ids,
            eq(&vec![vec![101, 102], vec![103, 104, 105]])
        );
    }

    #[gtest]
    fn rejects_flat_mutually_exclusive_vm_ids() {
        let toml = MINIMAL.replace(
            "[proxmox]",
            "[manager]\nmutually-exclusive-vm-ids = [101, 102]\n\n[proxmox]",
        );

        assert_that!(parse(&toml), err(anything()));
    }

    #[gtest]
    fn parses_target_overrides() {
        let toml = MINIMAL.replace(
            "vm-id = 101",
            "vm-id = 101\nmax-idle-secs = 42\nshould-proxy = false\npreserve-host-header = true\ndefault-url = \"https://vm1\"",
        );
        let settings = parse(&toml).unwrap();
        let target = &settings.targets[0];

        assert_that!(target.max_idle_secs, eq(Some(42)));
        assert_that!(target.should_proxy, is_false());
        assert_that!(target.preserve_host_header, is_true());
        assert_that!(target.default_url.as_deref(), eq(Some("https://vm1")));
    }

    #[gtest]
    fn parses_direct_mode_override() {
        let toml = MINIMAL.replace("[proxmox]", "[manager]\ndirect-mode = true\n\n[proxmox]");
        let settings = parse(&toml).unwrap();

        assert_that!(settings.manager.direct_mode, is_true());
    }

    #[gtest]
    fn parses_proxy_client_timeout_overrides() {
        let toml = MINIMAL.replace(
            "[proxmox]",
            "[client]\nproxy-client-connect-timeout-ms = 0\nproxy-client-timeout-ms = 42\n\n[proxmox]",
        );
        let settings = parse(&toml).unwrap();

        assert_that!(settings.client.proxy_client_connect_timeout_ms, eq(0));
        assert_that!(settings.client.proxy_client_timeout_ms, eq(42));
    }

    #[gtest]
    fn parses_authentication_static_token_hash_override() {
        let toml = MINIMAL.replace(
            "[proxmox]",
            "[authentication]\nmethod = \"static-token\"\n\n[authentication.static-token]\nhash = \"e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855\"\n\n[proxmox]",
        );
        let settings = parse(&toml).unwrap();

        assert_that!(
            settings.authentication,
            matches_pattern!(Some(matches_pattern!(PwpAuthenticationSettings {
                method: eq(&PwpAuthenticationMethod::StaticToken),
                static_token: some(matches_pattern!(PwpStaticTokenAuthenticationSettings {
                    hash: eq("e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855")
                }))
            })))
        );
    }

    #[gtest]
    fn rejects_unknown_auth_method() {
        let toml = MINIMAL.replace(
            "[proxmox]",
            "[authentication]\nmethod = \"oauth2\"\n\n[proxmox]",
        );

        assert_that!(parse(&toml), err(anything()));
    }

    #[gtest]
    fn parses_environment_variable_overrides() {
        unsafe {
            std::env::set_var("PWP_SERVER__LISTEN_PORT", "9999");
            std::env::set_var("PWP_MANAGER__MAX_IDLE_SECS", "42");
            std::env::set_var("PWP_PROXMOX__TOKEN_SECRET", "envsecret");
        }

        let settings: PwpSettings = Config::builder()
            .add_source(config::File::from_str(MINIMAL, FileFormat::Toml))
            .add_source(crate::environment_source())
            .build()
            .unwrap()
            .try_deserialize()
            .unwrap();

        assert_that!(settings.server.listen_port, eq(9999));
        assert_that!(settings.manager.max_idle_secs, eq(42));
        assert_that!(settings.proxmox.token_secret, eq("envsecret"));
        // Settings without an environment override keep their file values
        assert_that!(settings.server.listen_address, eq("127.0.0.1"));

        unsafe {
            std::env::remove_var("PWP_SERVER__LISTEN_PORT");
            std::env::remove_var("PWP_MANAGER__MAX_IDLE_SECS");
            std::env::remove_var("PWP_PROXMOX__TOKEN_SECRET");
        }
    }

    #[gtest]
    fn missing_required_fields_are_rejected() {
        assert_that!(parse("[manager]\n"), err(anything()));
        assert_that!(parse(&MINIMAL.replace("vm-id = 101", "")), err(anything()));
    }
}
