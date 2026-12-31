use crate::atomic_unsigned_second_instant::AtomicUnsignedSecondInstant;
use crate::error::PwpError;
use crate::manager::active_vm::{PwpActiveVm, PwpOngoingRequestGuard};
use crate::proxmox::PwpProxmoxNode;
use crate::settings::PwpSettings;
use crate::target::PwpProxyTarget;
use axum::body::Body;
use axum::http::Request;
use futures_util::future;
use futures_util::future::{BoxFuture, FutureExt, OptionFuture, select_all};
use jiff::{SignedDuration, Timestamp};
use log::{debug, info, warn};
use std::collections::{BTreeMap, BTreeSet};
use std::net::{AddrParseError, IpAddr, SocketAddr};
use std::str::FromStr;
use std::sync::Arc;
use tokio::select;
use tokio::sync::{Mutex, Notify};
use tokio::time::{Duration, Instant, interval, sleep, sleep_until};
use url::Url;

pub mod active_vm;
pub mod settings;

#[derive(Clone)]
pub struct PwpActiveNodeFuture<'f> {
    pub future: future::Shared<BoxFuture<'f, Result<(), PwpError>>>,
}

#[derive(Clone)]
pub struct PwpActiveVmFuture<'f> {
    pub future: future::Shared<BoxFuture<'f, Result<Arc<PwpOngoingRequestGuard>, PwpError>>>,
}

pub struct PwpManager {
    proxmox_node: PwpProxmoxNode,
    proxy_targets: Vec<Arc<PwpProxyTarget>>,
    active_node_future: Arc<Mutex<Option<PwpActiveNodeFuture<'static>>>>,
    active_vm_futures: Arc<Mutex<BTreeMap<u32, PwpActiveVmFuture<'static>>>>,
    active_vms: Arc<Mutex<BTreeMap<u32, PwpActiveVm>>>,
    active_vm_change_notify: Notify,
    pending_shutdown_vms: Arc<Mutex<BTreeSet<u32>>>,

    direct_mode: bool,
    trusted_proxy_addresses: Option<Vec<IpAddr>>,
    mutually_exclusive_vm_ids: Vec<Vec<u32>>,
    treat_non_managed_vms_as_mutually_exclusive: bool,
    prevent_shutdown_when_non_managed_vms_active: bool,
    max_idle_duration: Duration,
    reachability_check_delay_duration: Duration,
    guest_agent_ping_delay_duration: Duration,
    vm_start_timeout_duration: Duration,
    wake_on_lan_every_duration: Duration,
    wake_on_lan_attempts: u32,
    active_vm_refresh_every_duration: Duration,
    active_vm_refresh_timeout_duration: Duration,
    post_shutdown_check_every_duration: Duration,
    post_shutdown_check_timeout_duration: Duration,
    last_active_vm_refresh: AtomicUnsignedSecondInstant,
}

impl PwpManager {
    pub async fn new(settings: PwpSettings) -> Result<Arc<Self>, PwpError> {
        info!("Starting Proxmox Wake-on-LAN proxy manager");

        let direct_mode = settings.manager.direct_mode;
        let proxmox_node = PwpProxmoxNode::new(settings.proxmox)?;
        let proxy_targets = settings
            .targets
            .into_iter()
            .map(PwpProxyTarget::new)
            .map(Arc::new)
            .collect::<Vec<_>>();

        if direct_mode && proxy_targets.len() != 1 {
            return Err(PwpError::DirectModeRequiresExactlyOneTarget(
                proxy_targets.len(),
            ));
        }

        if direct_mode {
            info!("Direct mode enabled, will ignore 'X-Proxy-URL' and 'X-Proxy-Target' headers");
        }

        let mut max_idle_durations_by_vm_id = BTreeMap::new();
        for proxy_target in proxy_targets.iter() {
            let existing = max_idle_durations_by_vm_id
                .entry(proxy_target.vm_id())
                .or_insert(proxy_target.max_idle_duration());

            if *existing != proxy_target.max_idle_duration() {
                return Err(PwpError::ConflictingSharedVmMaxIdleSecs(
                    proxy_target.vm_id(),
                ));
            }
        }

        let active_node_future = Arc::new(Mutex::new(None));
        let active_vm_futures = Arc::new(Mutex::new(BTreeMap::new()));
        let active_vms = Arc::new(Mutex::new(BTreeMap::new()));
        let active_vm_change_notify = Notify::new();
        let pending_shutdown_vms = Arc::new(Mutex::new(BTreeSet::new()));

        let settings = settings.manager;

        let trusted_proxy_addresses = settings
            .trusted_proxy_addresses
            .map(|trusted_proxy_addresses| {
                trusted_proxy_addresses
                    .iter()
                    .map(String::as_str)
                    .map(IpAddr::from_str)
                    .collect::<Result<Vec<_>, AddrParseError>>()
            })
            .transpose()
            .map_err(PwpError::InvalidTrustedProxyAddress)?;

        let mutually_exclusive_vm_ids = settings.mutually_exclusive_vm_ids;
        let treat_non_managed_vms_as_mutually_exclusive =
            settings.treat_non_managed_vms_as_mutually_exclusive;
        let prevent_shutdown_when_non_managed_vms_active =
            settings.prevent_shutdown_when_non_managed_vms_active;
        let max_idle_duration = Duration::from_secs(settings.max_idle_secs);
        let reachability_check_delay_duration =
            Duration::from_millis(settings.reachability_check_delay_ms);
        let guest_agent_ping_delay_duration =
            Duration::from_millis(settings.guest_agent_ping_delay_ms);
        let vm_start_timeout_duration = Duration::from_secs(settings.vm_start_timeout_secs);
        let wake_on_lan_every_duration = Duration::from_secs(settings.wake_on_lan_every_secs);
        let wake_on_lan_attempts = settings.wake_on_lan_attempts;
        let active_vm_refresh_every_duration =
            Duration::from_secs(settings.active_vm_refresh_every_secs);
        let active_vm_refresh_timeout_duration =
            Duration::from_secs(settings.active_vm_refresh_timeout_secs);
        let post_shutdown_check_every_duration =
            Duration::from_secs(settings.post_shutdown_check_every_sec);
        let post_shutdown_check_timeout_duration =
            Duration::from_secs(settings.post_shutdown_check_timeout_sec);
        let last_active_vm_refresh = AtomicUnsignedSecondInstant::now();

        info!(
            "Will sleep {:.2}s after performing each reachability check when starting the Proxmox node",
            reachability_check_delay_duration.as_secs_f32()
        );
        info!(
            "Will sleep {:.2}s after performing each guest agent ping when starting a VM on the Proxmox node",
            guest_agent_ping_delay_duration.as_secs_f32()
        );
        info!(
            "Will send Wake-on-LAN packets every {:.2}s when starting the Proxmox node",
            wake_on_lan_every_duration.as_secs_f32()
        );
        info!(
            "Will send a maximum of {wake_on_lan_attempts} Wake-on-LAN packet(s) when starting the Proxmox node"
        );

        if !mutually_exclusive_vm_ids.is_empty() {
            info!(
                "Will start VMs in these groups one at a time (mutually exclusive): {mutually_exclusive_vm_ids:?}"
            );
        }

        if treat_non_managed_vms_as_mutually_exclusive {
            info!("Will treat non-managed VMs as mutually exclusive");
            info!("Will shutdown Proxmox node when all VMs are shut down");
        } else {
            info!("Will shutdown Proxmox node when all managed VMs are shut down");
        }

        let manager = Arc::new(Self {
            proxmox_node,
            proxy_targets,
            active_node_future,
            active_vm_futures,
            active_vms,
            active_vm_change_notify,
            pending_shutdown_vms,

            direct_mode,
            trusted_proxy_addresses,
            mutually_exclusive_vm_ids,
            treat_non_managed_vms_as_mutually_exclusive,
            prevent_shutdown_when_non_managed_vms_active,
            max_idle_duration,
            reachability_check_delay_duration,
            guest_agent_ping_delay_duration,
            vm_start_timeout_duration,
            wake_on_lan_every_duration,
            wake_on_lan_attempts,
            active_vm_refresh_every_duration,
            active_vm_refresh_timeout_duration,
            post_shutdown_check_every_duration,
            post_shutdown_check_timeout_duration,
            last_active_vm_refresh,
        });

        // Establish the initial active VM state from the node.
        manager.clone().refresh_active_vms().await?;

        Ok(manager)
    }

    pub fn authenticate(self: Arc<Self>, peer_address: &SocketAddr) -> Result<(), PwpError> {
        if let Some(trusted_proxy_addresses) = self.trusted_proxy_addresses.as_ref() {
            if !trusted_proxy_addresses.contains(&peer_address.ip()) {
                Err(PwpError::AccessDenied)
            } else {
                Ok(())
            }
        } else {
            Ok(())
        }
    }

    pub fn choose_proxy_target(
        self: Arc<Self>,
        request: &Request<Body>,
    ) -> Result<Arc<PwpProxyTarget>, PwpError> {
        if self.direct_mode {
            if request.headers().contains_key("X-Proxy-Target") {
                warn!("Direct mode enabled, ignoring 'X-Proxy-Target' header");
            }

            return Ok(self.proxy_targets[0].clone());
        }

        let target_headers = request
            .headers()
            .get_all("X-Proxy-Target")
            .into_iter()
            .collect::<Vec<_>>();

        if target_headers.len() != 1 {
            if self.proxy_targets.len() == 1 {
                debug!(
                    "Using the only configured proxy target and ignoring 'X-Proxy-Target' header"
                );
                return Ok(self.proxy_targets[0].clone());
            }

            return Err(PwpError::MissingOrDuplicateProxyTargetHeader);
        }

        let target_header = target_headers[0]
            .to_str()
            .map_err(Arc::new)
            .map_err(PwpError::InvalidProxyTargetHeader)?;

        if target_header.trim().is_empty() {
            if self.proxy_targets.len() == 1 {
                debug!(
                    "Using the only configured proxy target and ignoring 'X-Proxy-Target' header"
                );
                return Ok(self.proxy_targets[0].clone());
            }

            return Err(PwpError::MissingOrDuplicateProxyTargetHeader);
        }

        debug!("Choosing proxy target by name: {target_header}");

        let mut chosen_proxy_target = None;

        for current_proxy_target in self.proxy_targets.iter() {
            if current_proxy_target.name() == target_header {
                if chosen_proxy_target.is_some() {
                    return Err(PwpError::DuplicateProxyTargetName(
                        target_header.to_string(),
                    ));
                }

                chosen_proxy_target = Some(current_proxy_target.clone());
            }
        }

        chosen_proxy_target.ok_or_else(|| PwpError::MissingProxyTarget(target_header.to_string()))
    }

    pub fn choose_proxy_url(
        self: Arc<Self>,
        request: &Request<Body>,
        proxy_target: Arc<PwpProxyTarget>,
    ) -> Result<Option<Url>, PwpError> {
        let header_url = if self.direct_mode {
            if request.headers().contains_key("X-Proxy-URL") {
                warn!("Direct mode enabled, ignoring 'X-Proxy-URL' header");
            }

            None
        } else {
            let url_headers = request
                .headers()
                .get_all("X-Proxy-URL")
                .into_iter()
                .collect::<Vec<_>>();

            if url_headers.len() > 1 {
                return Err(PwpError::DuplicateProxyUrlHeader);
            }

            url_headers
                .first()
                .map(|url_header| {
                    url_header
                        .to_str()
                        .map_err(Arc::new)
                        .map_err(PwpError::InvalidProxyUrlHeader)
                })
                .transpose()?
        };

        if !proxy_target.should_proxy() {
            debug!(
                "Proxy target '{}' is not configured to proxy, ignoring all proxy URL sources",
                proxy_target.name()
            );
            Ok(None)
        } else if let Some(header_url) = header_url {
            debug!(
                "Proxy target '{}' is configured to proxy, using URL provided in the 'X-Proxy-URL' header",
                proxy_target.name()
            );
            Ok(Some(
                Url::parse(header_url).map_err(PwpError::InvalidHeaderUrl)?,
            ))
        } else if let Some(target_url) = proxy_target.default_url() {
            debug!(
                "Proxy target '{}' is configured to proxy, using URL provided in the target configuration",
                proxy_target.name()
            );
            let mut target_url = Url::parse(target_url).map_err(PwpError::InvalidProxyTargetUrl)?;

            if target_url.host_str().is_some() {
                let request_uri = request.uri();
                target_url.set_path(request_uri.path());
                target_url.set_query(request_uri.query());

                Ok(Some(target_url))
            } else {
                Err(PwpError::MissingProxyTargetUrlHost)
            }
        } else {
            Err(PwpError::MissingProxyUrl)
        }
    }

    pub async fn handle_vm_shutdowns(self: Arc<Self>) -> ! {
        info!("Starting VM shutdown handler");

        loop {
            let active_vm_idle_notify_futures = self
                .active_vms
                .lock()
                .await
                .iter()
                .map(|(active_vm_id, active_vm)| {
                    let active_vm_id = *active_vm_id;
                    let active_vm = active_vm.clone();
                    async move {
                        active_vm.idle_notify().notified().await;
                        (active_vm_id, active_vm)
                    }
                    .boxed()
                })
                .collect::<Vec<_>>();

            let next_active_vm_idle_notify_future: OptionFuture<_> =
                if active_vm_idle_notify_futures.is_empty() {
                    None.into()
                } else {
                    Some(select_all(active_vm_idle_notify_futures)).into()
                };

            let (active_vm_id, active_vm) = select! {
                Some((active_vm_id_and_vm, _, _)) = next_active_vm_idle_notify_future => active_vm_id_and_vm,
                _ = self.active_vm_change_notify.notified() => continue,
            };

            let active_vm_shutdown_at = active_vm.shutdown_at();

            info!(
                "Waiting until '{}' before shutting down VM: {active_vm_id}",
                Self::format_instant(active_vm_shutdown_at)
            );

            select! {
                _ = sleep_until(active_vm_shutdown_at) => {
                    if let Err(error) = self.shutdown_vm(active_vm_id).await {
                        warn!("Failed to shut down VM '{active_vm_id}': {error}");
                    }

                    let active_vms_empty = {
                        let mut active_vm_guard = self.active_vms.lock().await;
                        active_vm_guard.remove(&active_vm_id);
                        active_vm_guard.is_empty()
                    };

                    if !active_vms_empty {
                        continue;
                    }

                    match self.clone().refresh_active_vms().await {
                        Ok(Some(running_vm_ids)) if running_vm_ids.is_empty() => {}
                        Ok(Some(_)) => {
                            if self.prevent_shutdown_when_non_managed_vms_active {
                                info!("Non-managed VMs are running, will not shutdown the Proxmox node");
                                continue;
                            }

                            info!("Non-managed VMs are running but shutdown prevention is off");
                        }
                        Ok(None) => {
                            warn!("Failed to get running VM ids: node unreachable");
                            continue;
                        }
                        Err(error) => {
                            warn!("Failed to get running VM ids: {error}");
                            continue;
                        }
                    }

                    if let Err(error) = self.proxmox_node.shutdown().await {
                        warn!("Failed to shutdown the Proxmox node: {error}");
                    }
                },
                _ = active_vm.busy_notify().notified() => {
                    info!("Request received, stopping VM '{active_vm_id}' shutdown timer");
                    continue;
                }
                _ = active_vm.external_shutdown_notify().notified() => {
                    info!("VM '{active_vm_id}' shut down externally, stopping shutdown timer");
                    continue;
                }
                _ = self.active_vm_change_notify.notified() => {
                    info!("Active VMs changed, stopping VM '{active_vm_id}' shutdown timer");

                    // Need to restore the Notify status of the active VM, otherwise it will never shut down
                    active_vm.idle_notify().notify_one();

                    continue;
                }
            }
        }
    }

    pub async fn handle_active_vm_refreshes(self: Arc<Self>) -> ! {
        info!("Starting active VM refresh handler");

        let mut refresh_interval = interval(self.active_vm_refresh_every_duration);

        loop {
            refresh_interval.tick().await;

            let since_last_refresh =
                Instant::now().duration_since(self.last_active_vm_refresh.as_instant());

            if since_last_refresh < self.active_vm_refresh_timeout_duration {
                continue;
            }

            match self.clone().refresh_active_vms().await {
                Ok(Some(_)) => {}
                Ok(None) => {
                    debug!("Proxmox node is unreachable, skipping active VM refresh");
                }
                Err(error) => {
                    warn!("Failed to refresh active VMs: {error}");
                }
            }
        }
    }

    /// Queries the Proxmox API for running VMs and updates the active VMs cache.
    ///
    /// Adds managed VMs that are running but not tracked, and removes VMs that are
    /// no longer running (alerting `external_shutdown_notify` on them). Returns the
    /// list of running VM ids, or `None` if the node is unreachable.
    async fn refresh_active_vms(self: Arc<Self>) -> Result<Option<Vec<u32>>, PwpError> {
        let Some(running_vm_ids) = self.proxmox_node.get_running_vm_ids().await? else {
            return Ok(None);
        };

        let running: BTreeSet<u32> = running_vm_ids.iter().copied().collect();
        let pending_shutdown_vms = self.pending_shutdown_vms.lock().await.clone();

        let mut changed = false;

        {
            let mut active_vm_guard = self.active_vms.lock().await;

            let externally_shutdown_vm_ids = active_vm_guard
                .keys()
                .filter(|vm_id| !running.contains(vm_id))
                .copied()
                .collect::<Vec<_>>();

            for vm_id in externally_shutdown_vm_ids {
                if let Some(active_vm) = active_vm_guard.remove(&vm_id) {
                    info!("VM '{vm_id}' was shut down externally, removing from active VMs");
                    active_vm.external_shutdown_notify().notify_waiters();
                    changed = true;
                }
            }

            for vm_id in running_vm_ids.iter().copied() {
                if active_vm_guard.contains_key(&vm_id) {
                    continue;
                }

                if pending_shutdown_vms.contains(&vm_id) {
                    debug!("VM '{vm_id}' is pending shutdown, skipping activation");
                    continue;
                }

                let Some(proxy_target) = self
                    .proxy_targets
                    .iter()
                    .find(|proxy_target| proxy_target.vm_id() == vm_id)
                else {
                    debug!("VM '{vm_id}' is running but is not managed, ignoring");
                    continue;
                };

                info!("VM '{vm_id}' is running but not yet active, adding to active VMs");

                let vm_max_idle_duration = proxy_target
                    .max_idle_duration()
                    .unwrap_or(self.max_idle_duration);
                let active_vm = PwpActiveVm::new(vm_id, true, vm_max_idle_duration);
                active_vm_guard.insert(vm_id, active_vm);
                changed = true;
            }
        }

        if changed {
            self.active_vm_change_notify.notify_waiters();
        }

        self.last_active_vm_refresh.set_to_now();

        Ok(Some(running_vm_ids))
    }

    pub async fn ensure_active_vm_for_target(
        self: Arc<Self>,
        proxy_target: Arc<PwpProxyTarget>,
    ) -> Result<Arc<PwpOngoingRequestGuard>, PwpError> {
        let target_vm_id = proxy_target.vm_id();

        let active_vm_future = {
            let mut active_vm_futures_guard = self.active_vm_futures.lock().await;

            if let Some(active_vm_future) = active_vm_futures_guard.get(&target_vm_id) {
                active_vm_future.clone()
            } else {
                let conflicting_vm_ids = self.conflicting_vm_ids(target_vm_id);

                {
                    if let Some(starting_vm_id) = active_vm_futures_guard
                        .keys()
                        .find(|vm_id| conflicting_vm_ids.contains(vm_id))
                    {
                        info!(
                            "VM '{target_vm_id}' is required for request but manager is currently starting conflicting VM '{starting_vm_id}'"
                        );
                        return Err(PwpError::ProxmoxNodeBusy);
                    }
                }

                let active_vm_future = self.clone().get_active_vm_future(proxy_target.clone());
                active_vm_futures_guard.insert(target_vm_id, active_vm_future.clone());
                active_vm_future
            }
        };

        active_vm_future.future.await
    }

    fn get_active_vm_future(
        self: Arc<Self>,
        proxy_target: Arc<PwpProxyTarget>,
    ) -> PwpActiveVmFuture<'static> {
        let target_vm_id = proxy_target.vm_id();

        let future = async move {
            let result = self.clone().start_vm(proxy_target).await;
            self.active_vm_futures.lock().await.remove(&target_vm_id);
            result
        }
        .boxed()
        .shared();

        PwpActiveVmFuture { future }
    }

    async fn start_vm(
        self: Arc<Self>,
        proxy_target: Arc<PwpProxyTarget>,
    ) -> Result<Arc<PwpOngoingRequestGuard>, PwpError> {
        let target_vm_id = proxy_target.vm_id();

        {
            let ongoing_request_guard = self
                .active_vms
                .lock()
                .await
                .get(&target_vm_id)
                .map(|active_vm| active_vm.handle_request());

            info!(
                "Ensuring VM '{target_vm_id}' is active for proxy target: {}",
                proxy_target.name()
            );

            self.clone().ensure_active_node().await?;

            let running_vm_ids = self
                .clone()
                .refresh_active_vms()
                .await?
                .ok_or(PwpError::ProxmoxNodeStartTimedOut)?;

            let target_is_mutually_exclusive = self.is_mutually_exclusive(target_vm_id);
            let conflicting_vm_ids = self.conflicting_vm_ids(target_vm_id);
            let running_mutually_exclusive_vm_ids = running_vm_ids
                .iter()
                .copied()
                .filter(|vm_id| {
                    if *vm_id == target_vm_id {
                        return false;
                    }

                    if conflicting_vm_ids.contains(vm_id) {
                        return true;
                    }

                    if !target_is_mutually_exclusive
                        || !self.treat_non_managed_vms_as_mutually_exclusive
                    {
                        return false;
                    }

                    if self
                        .proxy_targets
                        .iter()
                        .any(|proxy_target| proxy_target.vm_id() == *vm_id)
                    {
                        return false;
                    }

                    true
                })
                .collect::<Vec<_>>();

            if running_vm_ids.is_empty() {
                info!("Proxmox node is running with no VMs");
            } else {
                info!("Proxmox node is running with VMs: {running_vm_ids:?}");
            }

            if !running_mutually_exclusive_vm_ids.is_empty() {
                info!(
                    "Proxmox node is running mutually exclusive VMs: {running_mutually_exclusive_vm_ids:?}"
                );
            }

            let need_to_start_vm = !running_vm_ids.contains(&target_vm_id);
            let can_start_vm = running_mutually_exclusive_vm_ids.is_empty();

            if need_to_start_vm && can_start_vm {
                self.proxmox_node.start_vm(target_vm_id).await?;
            } else if need_to_start_vm {
                info!(
                    "VM '{target_vm_id}' needs to be started on the Proxmox node, which is already running (a) conflicting VM(s): {running_mutually_exclusive_vm_ids:?}"
                );
                return Err(PwpError::ProxmoxNodeBusy);
            }

            let mut vm_running = self.proxmox_node.ping_vm_guest_agent(target_vm_id).await?;

            if !vm_running {
                info!("VM guest agent ping failed, will wait for VM to start");

                let mut vm_start_timeout = sleep(self.vm_start_timeout_duration).boxed();

                while !vm_running {
                    select! {
                        _ = &mut vm_start_timeout => {
                            let active_vm = match self.clone().refresh_active_vms().await? {
                                Some(running_vm_ids) if running_vm_ids.contains(&target_vm_id) => {
                                    info!("Failed to start VM '{target_vm_id}' but it reports as running, will try shutting it down");

                                    let active_vm = {
                                        let mut active_vm_guard = self.active_vms.lock().await;
                                        let active_vm = PwpActiveVm::new(target_vm_id, true, Duration::ZERO);
                                        active_vm_guard.insert(target_vm_id, active_vm.clone());
                                        active_vm
                                    };

                                    self.active_vm_change_notify.notify_waiters();

                                    Some(active_vm)
                                }
                                _ => {
                                    warn!("Failed to start VM '{target_vm_id}'");
                                    None
                                },
                            };

                            return Err(PwpError::ProxmoxVmStartTimedOut(active_vm));
                        },
                        _ = sleep(self.guest_agent_ping_delay_duration) => {},
                    }

                    vm_running = self.proxmox_node.ping_vm_guest_agent(target_vm_id).await?;
                }
            }

            info!("VM guest agent ping succeeded");

            let (ongoing_request_guard, active_vm_created) =
                if let Some(ongoing_request_guard) = ongoing_request_guard {
                    (ongoing_request_guard, false)
                } else {
                    let mut active_vm_guard = self.active_vms.lock().await;
                    let active_vm = PwpActiveVm::new(
                        target_vm_id,
                        false,
                        proxy_target
                            .max_idle_duration()
                            .unwrap_or(self.max_idle_duration),
                    );
                    active_vm_guard.insert(target_vm_id, active_vm.clone());
                    (active_vm.handle_request(), true)
                };

            if active_vm_created {
                self.active_vm_change_notify.notify_waiters();
            }

            Ok(ongoing_request_guard)
        }
    }

    async fn shutdown_vm(&self, vm_id: u32) -> Result<(), PwpError> {
        self.pending_shutdown_vms.lock().await.insert(vm_id);
        let upid = self.proxmox_node.shutdown_vm(vm_id).await?;

        // Wait until the shutdown task completes before proceeding.
        let wait_deadline = Instant::now() + self.post_shutdown_check_timeout_duration;

        loop {
            sleep(self.post_shutdown_check_every_duration).await;

            if Instant::now() >= wait_deadline {
                warn!("Timed out waiting for VM '{vm_id}' to shut down");
                break;
            }

            match self.proxmox_node.get_task_status(&upid).await? {
                Some(task_status) if task_status.status == "stopped" => {
                    if task_status.exitstatus.as_deref() != Some("OK") {
                        warn!(
                            "VM '{vm_id}' shutdown task did not complete cleanly: exitstatus = {:?}",
                            task_status.exitstatus
                        );
                    }
                    break;
                }
                Some(_) => {}
                None => {
                    warn!("Proxmox node unreachable while waiting for VM '{vm_id}' to shut down");
                    break;
                }
            }
        }

        self.pending_shutdown_vms.lock().await.remove(&vm_id);

        Ok(())
    }

    async fn ensure_active_node(self: Arc<Self>) -> Result<(), PwpError> {
        let active_node_future = self
            .active_node_future
            .lock()
            .await
            .get_or_insert_with(|| self.clone().get_active_node_future())
            .clone();

        active_node_future.future.await
    }

    fn get_active_node_future(self: Arc<Self>) -> PwpActiveNodeFuture<'static> {
        let future = async move {
            let result = self.clone().start_node().await;
            self.active_node_future.lock().await.take();
            result
        }
        .boxed()
        .shared();

        PwpActiveNodeFuture { future }
    }

    async fn start_node(self: Arc<Self>) -> Result<(), PwpError> {
        let mut running_vm_ids = self.clone().refresh_active_vms().await?;

        if running_vm_ids.is_none() {
            info!("Proxmox node is not running, will send Wake-on-LAN packet(s) to wake it up");

            let mut wake_on_lan_sent_count = 0u32;
            let mut wake_on_lan_interval = interval(self.wake_on_lan_every_duration);

            while running_vm_ids.is_none() {
                select! {
                    _ = wake_on_lan_interval.tick() => {
                        if wake_on_lan_sent_count >= self.wake_on_lan_attempts {
                            return Err(PwpError::ProxmoxNodeStartTimedOut);
                        }

                        self.proxmox_node.send_wake_on_lan().await?;
                        wake_on_lan_sent_count += 1;
                    }
                    _ = sleep(self.reachability_check_delay_duration) => {}
                }

                running_vm_ids = self.clone().refresh_active_vms().await?;
            }
        }

        Ok(())
    }

    fn is_mutually_exclusive(&self, vm_id: u32) -> bool {
        self.mutually_exclusive_vm_ids
            .iter()
            .any(|group| group.contains(&vm_id))
    }

    fn conflicting_vm_ids(&self, vm_id: u32) -> BTreeSet<u32> {
        self.mutually_exclusive_vm_ids
            .iter()
            .filter(|group| group.contains(&vm_id))
            .flatten()
            .copied()
            .filter(|other_vm_id| *other_vm_id != vm_id)
            .collect()
    }

    fn format_instant(instant: Instant) -> String {
        let now_instant = Instant::now();
        let now = Timestamp::now();

        let timestamp = if instant >= now_instant {
            now + SignedDuration::try_from(instant - now_instant).unwrap()
        } else {
            now - SignedDuration::try_from(now_instant - instant).unwrap()
        };

        timestamp.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test::initialize_test_context;
    use googletest::prelude::*;

    fn discard<T>(result: Result<T, PwpError>) -> Result<(), PwpError> {
        result.map(|_| ())
    }

    fn proxy_target(manager: &PwpManager, vm_id: u32) -> Arc<PwpProxyTarget> {
        manager
            .proxy_targets
            .iter()
            .find(|proxy_target| proxy_target.vm_id() == vm_id)
            .unwrap()
            .clone()
    }

    #[tokio::test]
    async fn direct_mode_rejects_multiple_targets() -> Result<(), PwpError> {
        let mut ctx =
            initialize_test_context("direct-mode = true", "", &[("vm1", 1, ""), ("vm2", 2, "")])
                .await?;
        ctx.mock_running_vms(&[]).await;

        let result = ctx.manager().await;

        assert_that!(
            discard(result),
            err(matches_pattern!(
                PwpError::DirectModeRequiresExactlyOneTarget(eq(&2))
            ))
        );

        Ok(())
    }

    #[tokio::test]
    async fn direct_mode_ignores_proxy_target_and_proxy_url_headers() -> Result<(), PwpError> {
        let mut ctx = initialize_test_context(
            "direct-mode = true",
            "",
            &[("vm1", 1, "default-url = \"http://vm1.example\"")],
        )
        .await?;
        ctx.mock_running_vms(&[]).await;
        let manager = ctx.manager().await?;

        let request = Request::builder()
            .method("GET")
            .uri("http://ignored.example/path?q=1")
            .header("X-Proxy-Target", "vm2")
            .header("X-Proxy-URL", "http://evil.example/")
            .body(Body::empty())
            .unwrap();

        let target = manager.clone().choose_proxy_target(&request)?;
        assert_that!(target.name(), eq("vm1"));

        let url = manager.clone().choose_proxy_url(&request, target)?.unwrap();
        assert_that!(url.as_str(), eq("http://vm1.example/path?q=1"));

        Ok(())
    }

    #[tokio::test]
    async fn is_mutually_exclusive_checks_all_groups() -> Result<(), PwpError> {
        let mut ctx = initialize_test_context(
            "mutually-exclusive-vm-ids = [[1, 2], [3, 4]]",
            "",
            &[("vm1", 1, "")],
        )
        .await?;
        ctx.mock_running_vms(&[]).await;
        let manager = ctx.manager().await?;

        assert_that!(manager.is_mutually_exclusive(1), is_true());
        assert_that!(manager.is_mutually_exclusive(4), is_true());
        assert_that!(manager.is_mutually_exclusive(5), is_false());

        Ok(())
    }

    #[tokio::test]
    async fn is_mutually_exclusive_without_groups_is_false() -> Result<(), PwpError> {
        let mut ctx = initialize_test_context("", "", &[("vm1", 1, "")]).await?;
        ctx.mock_running_vms(&[]).await;
        let manager = ctx.manager().await?;

        assert_that!(manager.is_mutually_exclusive(1), is_false());

        Ok(())
    }

    #[tokio::test]
    async fn conflicting_vm_ids_excludes_self_and_unrelated_groups() -> Result<(), PwpError> {
        let mut ctx = initialize_test_context(
            "mutually-exclusive-vm-ids = [[1, 2], [3, 4]]",
            "",
            &[("vm1", 1, "")],
        )
        .await?;
        ctx.mock_running_vms(&[]).await;
        let manager = ctx.manager().await?;

        assert_that!(manager.conflicting_vm_ids(1), elements_are![eq(&2)]);
        assert_that!(manager.conflicting_vm_ids(4), elements_are![eq(&3)]);
        assert_that!(manager.conflicting_vm_ids(5), is_empty());

        Ok(())
    }

    #[tokio::test]
    async fn conflicting_vm_ids_is_not_transitive_across_groups() -> Result<(), PwpError> {
        let mut ctx = initialize_test_context(
            "mutually-exclusive-vm-ids = [[1, 2], [2, 3]]",
            "",
            &[("vm1", 1, "")],
        )
        .await?;
        ctx.mock_running_vms(&[]).await;
        let manager = ctx.manager().await?;

        assert_that!(manager.conflicting_vm_ids(1), elements_are![eq(&2)]);
        assert_that!(manager.conflicting_vm_ids(2), elements_are![eq(&1), eq(&3)]);
        assert_that!(manager.conflicting_vm_ids(3), elements_are![eq(&2)]);

        Ok(())
    }

    #[tokio::test]
    async fn conflicting_vm_ids_handles_group_with_duplicates() -> Result<(), PwpError> {
        let mut ctx = initialize_test_context(
            "mutually-exclusive-vm-ids = [[1, 1, 2]]",
            "",
            &[("vm1", 1, "")],
        )
        .await?;
        ctx.mock_running_vms(&[]).await;
        let manager = ctx.manager().await?;

        assert_that!(manager.conflicting_vm_ids(1), elements_are![eq(&2)]);

        Ok(())
    }

    #[gtest]
    fn format_instant_returns_rfc3339_for_future_instant() {
        let offset = SignedDuration::from_secs(3600);
        let before = Timestamp::now();
        let formatted = PwpManager::format_instant(Instant::now() + Duration::from_secs(3600));
        let after = Timestamp::now();

        let parsed: Timestamp = formatted.parse().unwrap();

        assert_that!(parsed, all![ge(before + offset), le(after + offset)]);
    }

    #[tokio::test]
    async fn new_rejects_shared_vm_with_differing_max_idle_secs() -> Result<(), PwpError> {
        let mut ctx = initialize_test_context(
            "",
            "",
            &[
                ("a", 1, "max-idle-secs = 10"),
                ("b", 1, "max-idle-secs = 20"),
            ],
        )
        .await?;
        ctx.mock_running_vms(&[]).await;

        let result = ctx.manager().await;

        assert_that!(
            discard(result),
            err(matches_pattern!(PwpError::ConflictingSharedVmMaxIdleSecs(
                eq(&1)
            )))
        );

        Ok(())
    }

    #[tokio::test]
    async fn new_accepts_shared_vm_with_equal_max_idle_secs() -> Result<(), PwpError> {
        let mut ctx = initialize_test_context(
            "",
            "",
            &[
                ("a", 1, "max-idle-secs = 10"),
                ("b", 1, "max-idle-secs = 10"),
            ],
        )
        .await?;
        ctx.mock_running_vms(&[]).await;

        let manager = ctx.manager().await?;

        assert_that!(manager.proxy_targets.len(), eq(2));

        Ok(())
    }

    #[tokio::test]
    async fn new_tracks_only_running_managed_vms() -> Result<(), PwpError> {
        let mut ctx = initialize_test_context("", "", &[("vm1", 1, "")]).await?;
        ctx.mock_running_vms(&[1, 99]).await;
        let manager = ctx.manager().await?;

        let active_vm_ids = manager
            .active_vms
            .lock()
            .await
            .keys()
            .copied()
            .collect::<Vec<_>>();
        assert_that!(active_vm_ids, elements_are![eq(&1)]);

        Ok(())
    }

    #[tokio::test]
    async fn new_uses_target_max_idle_secs_for_running_vm() -> Result<(), PwpError> {
        let mut ctx = initialize_test_context(
            "max-idle-secs = 100",
            "",
            &[("vm1", 1, "max-idle-secs = 7"), ("vm2", 2, "")],
        )
        .await?;
        ctx.mock_running_vms(&[1, 2]).await;
        let manager = ctx.manager().await?;

        let active_vms = manager.active_vms.lock().await;
        assert_that!(
            active_vms[&1].max_idle_duration(),
            eq(Duration::from_secs(7))
        );
        assert_that!(
            active_vms[&2].max_idle_duration(),
            eq(Duration::from_secs(100))
        );

        Ok(())
    }

    #[tokio::test]
    async fn ensure_active_vm_does_not_start_running_vm() -> Result<(), PwpError> {
        let mut ctx = initialize_test_context("", "", &[("vm1", 1, "")]).await?;
        ctx.mock_running_vms(&[1]).await;
        let manager = ctx.manager().await?;
        let start = ctx
            .server
            .mock("POST", "/api2/json/nodes/node/qemu/1/status/start")
            .expect(0)
            .create_async()
            .await;
        let ping = ctx
            .server
            .mock("POST", "/api2/json/nodes/node/qemu/1/agent/ping")
            .with_body("{}")
            .expect(1)
            .create_async()
            .await;

        let result = manager
            .clone()
            .ensure_active_vm_for_target(proxy_target(&manager, 1))
            .await;

        assert_that!(discard(result), ok(anything()));
        start.assert_async().await;
        ping.assert_async().await;

        Ok(())
    }

    #[tokio::test]
    async fn ensure_active_vm_starts_stopped_vm_and_registers_it() -> Result<(), PwpError> {
        let mut ctx = initialize_test_context("", "", &[("vm1", 1, "")]).await?;
        ctx.mock_running_vms(&[]).await;
        let manager = ctx.manager().await?;
        let start = ctx
            .server
            .mock("POST", "/api2/json/nodes/node/qemu/1/status/start")
            .with_body("{}")
            .expect(1)
            .create_async()
            .await;
        ctx.server
            .mock("POST", "/api2/json/nodes/node/qemu/1/agent/ping")
            .with_body("{}")
            .create_async()
            .await;

        let result = manager
            .clone()
            .ensure_active_vm_for_target(proxy_target(&manager, 1))
            .await;

        assert_that!(discard(result), ok(anything()));
        start.assert_async().await;
        assert_that!(manager.active_vms.lock().await.contains_key(&1), is_true());
        assert_that!(manager.active_vm_futures.lock().await.len(), eq(0));

        Ok(())
    }

    #[tokio::test]
    async fn ensure_active_vm_rejects_vm_conflicting_with_running_one() -> Result<(), PwpError> {
        let mut ctx = initialize_test_context(
            "mutually-exclusive-vm-ids = [[1, 2]]",
            "",
            &[("vm1", 1, ""), ("vm2", 2, "")],
        )
        .await?;
        ctx.mock_running_vms(&[2]).await;
        let manager = ctx.manager().await?;
        let start = ctx
            .server
            .mock("POST", "/api2/json/nodes/node/qemu/1/status/start")
            .expect(0)
            .create_async()
            .await;

        let result = manager
            .clone()
            .ensure_active_vm_for_target(proxy_target(&manager, 1))
            .await;

        assert_that!(
            discard(result),
            err(matches_pattern!(PwpError::ProxmoxNodeBusy))
        );
        start.assert_async().await;

        Ok(())
    }

    #[tokio::test]
    async fn refresh_active_vms_adds_new_managed_running_vm() -> Result<(), PwpError> {
        let mut ctx = initialize_test_context("", "", &[("vm1", 1, ""), ("vm2", 2, "")]).await?;
        ctx.mock_running_vms(&[1]).await;
        let manager = ctx.manager().await?;

        ctx.mock_running_vms(&[1, 2]).await;

        let running_vm_ids = manager.clone().refresh_active_vms().await?.unwrap();

        assert_that!(running_vm_ids, elements_are![eq(&1), eq(&2)]);
        let active_vm_ids = manager
            .active_vms
            .lock()
            .await
            .keys()
            .copied()
            .collect::<Vec<_>>();
        assert_that!(active_vm_ids, elements_are![eq(&1), eq(&2)]);

        Ok(())
    }

    #[tokio::test]
    async fn refresh_active_vms_ignores_new_non_managed_running_vm() -> Result<(), PwpError> {
        let mut ctx = initialize_test_context("", "", &[("vm1", 1, "")]).await?;
        ctx.mock_running_vms(&[1]).await;
        let manager = ctx.manager().await?;

        ctx.mock_running_vms(&[1, 99]).await;

        let running_vm_ids = manager.clone().refresh_active_vms().await?.unwrap();

        assert_that!(running_vm_ids, elements_are![eq(&1), eq(&99)]);
        assert_that!(
            manager
                .active_vms
                .lock()
                .await
                .keys()
                .copied()
                .collect::<Vec<_>>(),
            elements_are![eq(&1)]
        );

        Ok(())
    }

    #[tokio::test]
    async fn refresh_active_vms_removes_externally_stopped_vm_and_notifies() -> Result<(), PwpError>
    {
        let mut ctx = initialize_test_context("", "", &[("vm1", 1, ""), ("vm2", 2, "")]).await?;
        ctx.mock_running_vms(&[1, 2]).await;
        let manager = ctx.manager().await?;

        let external_shutdown_waiter = {
            let active_vm = manager.active_vms.lock().await[&2].clone();
            tokio::spawn(async move { active_vm.external_shutdown_notify().notified().await })
        };
        tokio::task::yield_now().await;

        ctx.mock_running_vms(&[1]).await;

        let running_vm_ids = manager.clone().refresh_active_vms().await?.unwrap();

        assert_that!(running_vm_ids, elements_are![eq(&1)]);
        assert_that!(
            manager
                .active_vms
                .lock()
                .await
                .keys()
                .copied()
                .collect::<Vec<_>>(),
            elements_are![eq(&1)]
        );
        assert_that!(
            tokio::time::timeout(Duration::from_secs(2), external_shutdown_waiter).await,
            ok(anything())
        );

        Ok(())
    }

    #[tokio::test]
    async fn refresh_active_vms_returns_none_when_node_unreachable() -> Result<(), PwpError> {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base_url = format!("http://{}", listener.local_addr().unwrap());
        drop(listener);

        let ctx =
            initialize_test_context("", &format!("base-url = \"{base_url}\""), &[("vm1", 1, "")])
                .await?;

        let manager = ctx.manager().await?;

        let result = manager.clone().refresh_active_vms().await?;

        assert_that!(result, none());

        Ok(())
    }

    #[tokio::test]
    async fn ensure_active_vm_starts_unrelated_vms_independently() -> Result<(), PwpError> {
        let mut ctx = initialize_test_context(
            "mutually-exclusive-vm-ids = [[1, 2]]",
            "",
            &[("vm1", 1, ""), ("vm3", 3, "")],
        )
        .await?;
        ctx.mock_running_vms(&[1]).await;
        let manager = ctx.manager().await?;
        let start = ctx
            .server
            .mock("POST", "/api2/json/nodes/node/qemu/3/status/start")
            .with_body("{}")
            .expect(1)
            .create_async()
            .await;
        ctx.server
            .mock("POST", mockito::Matcher::Regex(r"agent/ping$".into()))
            .with_body("{}")
            .create_async()
            .await;

        let (first, second) = tokio::join!(
            manager
                .clone()
                .ensure_active_vm_for_target(proxy_target(&manager, 1)),
            manager
                .clone()
                .ensure_active_vm_for_target(proxy_target(&manager, 3)),
        );

        assert_that!(discard(first), ok(anything()));
        assert_that!(discard(second), ok(anything()));
        start.assert_async().await;

        Ok(())
    }
}
