use serde::Deserialize;

#[derive(Deserialize, Debug, Clone)]
#[serde(rename_all = "kebab-case")]
pub struct PwpManagerSettings {
    #[serde(default)]
    pub direct_mode: bool,

    #[serde(default)]
    pub trusted_proxy_addresses: Option<Vec<String>>,

    #[serde(default)]
    pub mutually_exclusive_vm_ids: Vec<Vec<u32>>,

    #[serde(default = "default_treat_non_managed_vms_as_mutually_exclusive")]
    pub treat_non_managed_vms_as_mutually_exclusive: bool,

    #[serde(default = "default_prevent_shutdown_when_non_managed_vms_active")]
    pub prevent_shutdown_when_non_managed_vms_active: bool,

    #[serde(default = "default_max_idle_secs")]
    pub max_idle_secs: u64,

    #[serde(default = "default_reachability_check_delay_ms")]
    pub reachability_check_delay_ms: u64,

    #[serde(default = "default_guest_agent_ping_delay_ms")]
    pub guest_agent_ping_delay_ms: u64,

    #[serde(default = "default_vm_start_timeout_secs")]
    pub vm_start_timeout_secs: u64,

    #[serde(default = "default_wake_on_lan_every_secs")]
    pub wake_on_lan_every_secs: u64,

    #[serde(default = "default_wake_on_lan_attempts")]
    pub wake_on_lan_attempts: u32,

    #[serde(default = "default_active_vm_refresh_every_secs")]
    pub active_vm_refresh_every_secs: u64,

    #[serde(default = "default_active_vm_refresh_timeout_secs")]
    pub active_vm_refresh_timeout_secs: u64,

    #[serde(default = "default_post_shutdown_check_every_sec")]
    pub post_shutdown_check_every_sec: u64,

    #[serde(default = "default_post_shutdown_check_timeout_sec")]
    pub post_shutdown_check_timeout_sec: u64,
}

impl Default for PwpManagerSettings {
    fn default() -> Self {
        Self {
            direct_mode: false,
            trusted_proxy_addresses: None,
            mutually_exclusive_vm_ids: Vec::new(),
            treat_non_managed_vms_as_mutually_exclusive:
                default_treat_non_managed_vms_as_mutually_exclusive(),
            prevent_shutdown_when_non_managed_vms_active:
                default_prevent_shutdown_when_non_managed_vms_active(),
            max_idle_secs: default_max_idle_secs(),
            reachability_check_delay_ms: default_reachability_check_delay_ms(),
            guest_agent_ping_delay_ms: default_guest_agent_ping_delay_ms(),
            vm_start_timeout_secs: default_vm_start_timeout_secs(),
            wake_on_lan_every_secs: default_wake_on_lan_every_secs(),
            wake_on_lan_attempts: default_wake_on_lan_attempts(),
            active_vm_refresh_every_secs: default_active_vm_refresh_every_secs(),
            active_vm_refresh_timeout_secs: default_active_vm_refresh_timeout_secs(),
            post_shutdown_check_every_sec: default_post_shutdown_check_every_sec(),
            post_shutdown_check_timeout_sec: default_post_shutdown_check_timeout_sec(),
        }
    }
}

fn default_treat_non_managed_vms_as_mutually_exclusive() -> bool {
    true
}

fn default_prevent_shutdown_when_non_managed_vms_active() -> bool {
    true
}

fn default_max_idle_secs() -> u64 {
    300
}

fn default_reachability_check_delay_ms() -> u64 {
    500
}

fn default_guest_agent_ping_delay_ms() -> u64 {
    1000
}

fn default_vm_start_timeout_secs() -> u64 {
    30
}

fn default_wake_on_lan_every_secs() -> u64 {
    30
}

fn default_wake_on_lan_attempts() -> u32 {
    3
}

fn default_active_vm_refresh_every_secs() -> u64 {
    60
}

fn default_active_vm_refresh_timeout_secs() -> u64 {
    300
}

fn default_post_shutdown_check_every_sec() -> u64 {
    5
}

fn default_post_shutdown_check_timeout_sec() -> u64 {
    120
}
