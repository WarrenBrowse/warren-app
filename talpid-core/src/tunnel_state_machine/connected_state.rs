use futures::StreamExt;
use futures::channel::{mpsc, oneshot};
use futures::stream::Fuse;

use talpid_tunnel::{TunnelEvent, TunnelMetadata};
use talpid_types::net::{AllowedEndpoint, Endpoint};
use talpid_types::tunnel::{ErrorStateCause, FirewallPolicyError};
use talpid_types::{BoxedError, ErrorExt};

use crate::firewall::FirewallPolicy;
#[cfg(target_os = "macos")]
use crate::resolver::LOCAL_DNS_RESOLVER;
use talpid_dns::ResolvedDnsConfig;

use std::time::Instant;

use super::backend_params::BackendParams;
use super::connecting_state::{
    FLAP_MAX, FLAP_WINDOW, TunnelCloseEvent, note_reconnect_and_is_flapping, reset_flap_detector,
};
use super::{
    AfterDisconnect, ConnectingState, DisconnectingState, ErrorState, EventConsequence,
    EventResult, SharedTunnelStateValues, TunnelCommand, TunnelCommandReceiver, TunnelState,
    TunnelStateTransition,
};

pub(crate) type TunnelEventsReceiver =
    Fuse<mpsc::UnboundedReceiver<(TunnelEvent, oneshot::Sender<()>)>>;

/// How long a multi-hop tunnel is held through an offline window
/// before the state machine finally blocks with `IsOffline`. During a
/// WiFi<->ethernet switch the offline edge is transient (link flap +
/// DHCP, typically 2-5 s) and the QUIC connection migrates (or the
/// supervisor force-redials) without any teardown; blocking
/// immediately would destroy a tunnel that is about to self-heal.
/// Holding Connected is fail-closed by construction: the Connected
/// firewall policy only ever lets tunnel-interface traffic and
/// root-owned UDP to the relay out of a physical NIC, no matter what
/// the routing table does meanwhile.
const OFFLINE_GRACE: std::time::Duration = std::time::Duration::from_secs(15);

/// Decision for a `Connectivity` command while Connected. Pure so the
/// 8-cell matrix (single/multi-hop x grace armed/not x online/offline)
/// is unit-testable without a state machine harness.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GraceAction {
    /// Offline on a multi-hop tunnel with no grace armed: arm it.
    Arm,
    /// Offline while the grace is already armed: keep waiting.
    Hold,
    /// Online: clear any armed grace, the tunnel survived.
    Cancel,
    /// Offline on a single-hop tunnel: block immediately (no
    /// migration nor supervisor redial exists on that path).
    Block,
}

fn grace_action(is_multi_hop: bool, grace_armed: bool, is_offline: bool) -> GraceAction {
    match (is_offline, is_multi_hop, grace_armed) {
        (false, _, _) => GraceAction::Cancel,
        (true, false, _) => GraceAction::Block,
        (true, true, false) => GraceAction::Arm,
        (true, true, true) => GraceAction::Hold,
    }
}

/// The `TunnelEndpoint` published on the Connected transition.
///
/// Unlike the Connecting transition (which can only echo the requested
/// settings, negotiation has not happened yet), Connected overrides the fields
/// the tunnel monitor MEASURES with its metadata: a requested-but-ungranted
/// defense must never be published as active, and the path measurements
/// (effective MTU, per-leg delivery count) exist nowhere else. A mid-session
/// metadata refresh re-enters here, which is how a later measurement reaches
/// the published endpoint. The relay a live migration landed on replaces the
/// one the parameters name: the entry of a two-node circuit, the node itself
/// of a one-node circuit. That same hop is named over TCP while the session
/// rides the TLS-over-TCP carrier.
fn connected_tunnel_endpoint(
    tunnel_parameters: &BackendParams,
    metadata: &TunnelMetadata,
) -> talpid_types::net::TunnelEndpoint {
    use talpid_types::net::TransportProtocol;

    let mut endpoint = talpid_types::net::TunnelEndpoint {
        tunnel_interface: Some(metadata.interface.clone()),
        daita: metadata.daita_active,
        effective_mtu: metadata.effective_mtu,
        legs_bonded: metadata.legs_bonded,
        legs_not_delivering: metadata.legs_not_delivering,
        ..tunnel_parameters.get_tunnel_endpoint()
    };
    let dialed_hop = match endpoint.entry_endpoint.as_mut() {
        Some(entry) => entry,
        None => &mut endpoint.endpoint,
    };
    if let Some(hop) = metadata.landed_next_hop {
        dialed_hop.address = hop;
    }
    dialed_hop.protocol = if metadata.over_carrier {
        TransportProtocol::Tcp
    } else {
        TransportProtocol::Udp
    };
    endpoint
}

/// The tunnel is up and working.
pub struct ConnectedState {
    metadata: TunnelMetadata,
    tunnel_events: TunnelEventsReceiver,
    tunnel_parameters: BackendParams,
    tunnel_close_event: TunnelCloseEvent,
    tunnel_close_tx: oneshot::Sender<()>,
    /// Armed while the host is offline on a multi-hop tunnel: when it
    /// expires with the host still offline, the state finally blocks
    /// with `IsOffline` (exactly the pre-grace consequence, delayed).
    offline_grace_deadline: Option<tokio::time::Instant>,
    /// The relay endpoints the tunnel may reach outside the tunnel: the next
    /// hop of its parameters, until the tunnel names others to migrate a live
    /// session onto (`TunnelEvent::PeerEndpoints`).
    peer_endpoints: Vec<Endpoint>,
}

impl ConnectedState {
    pub(super) fn enter(
        shared_values: &mut SharedTunnelStateValues,
        metadata: TunnelMetadata,
        tunnel_events: TunnelEventsReceiver,
        tunnel_parameters: BackendParams,
        tunnel_close_event: TunnelCloseEvent,
        tunnel_close_tx: oneshot::Sender<()>,
    ) -> (Box<dyn TunnelState>, TunnelStateTransition) {
        let mut connected_state = ConnectedState {
            metadata,
            tunnel_events,
            peer_endpoints: tunnel_parameters.get_next_hop_endpoints(),
            tunnel_parameters,
            tunnel_close_event,
            tunnel_close_tx,
            offline_grace_deadline: None,
        };

        // The offline edge can land while the monitor is between `Up`
        // and this `enter` (ConnectingState would otherwise have
        // blocked already). Multi-hop arms the grace right away;
        // single-hop blocks immediately, exactly as the Connectivity
        // command would have.
        if shared_values.connectivity.is_offline() {
            if connected_state.tunnel_parameters.is_multi_hop() {
                connected_state.offline_grace_deadline =
                    Some(tokio::time::Instant::now() + OFFLINE_GRACE);
                log::info!(
                    "Entering connected state while offline; holding the tunnel for \
                     migration (grace {OFFLINE_GRACE:?})"
                );
            } else {
                return DisconnectingState::enter(
                    shared_values,
                    connected_state.tunnel_close_tx,
                    connected_state.tunnel_close_event,
                    AfterDisconnect::Block(ErrorStateCause::IsOffline),
                );
            }
        }

        let tunnel_endpoint = connected_tunnel_endpoint(
            &connected_state.tunnel_parameters,
            &connected_state.metadata,
        );

        if let Err(error) = connected_state.set_firewall_policy(shared_values) {
            DisconnectingState::enter(
                shared_values,
                connected_state.tunnel_close_tx,
                connected_state.tunnel_close_event,
                AfterDisconnect::Block(ErrorStateCause::SetFirewallPolicyError(error)),
            )
        } else if let Err(error) = connected_state.set_dns(shared_values) {
            log::error!("{}", error.display_chain_with_msg("Failed to set DNS"));
            DisconnectingState::enter(
                shared_values,
                connected_state.tunnel_close_tx,
                connected_state.tunnel_close_event,
                AfterDisconnect::Block(ErrorStateCause::SetDnsError),
            )
        } else {
            (
                Box::new(connected_state),
                TunnelStateTransition::Connected(tunnel_endpoint),
            )
        }
    }

    fn set_firewall_policy(
        &self,
        shared_values: &mut SharedTunnelStateValues,
    ) -> Result<(), FirewallPolicyError> {
        let policy = self.get_firewall_policy(shared_values);
        shared_values
            .firewall
            .apply_policy(policy)
            .map_err(|error| {
                log::error!(
                    "{}",
                    error.display_chain_with_msg(
                        "Failed to apply firewall policy for connected state"
                    )
                );
                #[cfg(windows)]
                match error {
                    crate::firewall::Error::ApplyingConnectedPolicy(policy_error) => policy_error,
                    _ => FirewallPolicyError::Generic,
                }
                #[cfg(not(windows))]
                FirewallPolicyError::Generic
            })
    }

    /// The peer allowances of the connected policy: the tunnel's own sockets
    /// to each relay endpoint it named.
    fn allowed_peers(&self) -> Vec<AllowedEndpoint> {
        super::backend_params::relay_peers(self.peer_endpoints.iter().copied())
    }

    fn get_firewall_policy(&self, shared_values: &SharedTunnelStateValues) -> FirewallPolicy {
        #[cfg(target_os = "windows")]
        let exit_endpoint_ip = self
            .tunnel_parameters
            .get_exit_hop_endpoint()
            .map(|ep| ep.address.ip());

        let peer_endpoints = self.allowed_peers();

        #[cfg(target_os = "macos")]
        let redirect_interface = shared_values
            .runtime
            .block_on(shared_values.split_tunnel.interface());

        FirewallPolicy::Connected {
            peer_endpoints,
            #[cfg(target_os = "windows")]
            exit_endpoint_ip,
            tunnel: self.metadata.clone(),
            allow_lan: shared_values.allow_lan,
            lan_networks: shared_values.lan_networks.clone(),
            dns_config: Self::resolve_dns(&self.metadata, shared_values),
            #[cfg(target_os = "macos")]
            redirect_interface,
        }
    }

    fn resolve_dns(
        metadata: &TunnelMetadata,
        shared_values: &SharedTunnelStateValues,
    ) -> ResolvedDnsConfig {
        shared_values.dns_config.resolve(
            &metadata.gateways(),
            #[cfg(target_os = "macos")]
            53,
        )
    }

    fn set_dns(&self, shared_values: &mut SharedTunnelStateValues) -> Result<(), BoxedError> {
        let dns_config: ResolvedDnsConfig = Self::resolve_dns(&self.metadata, shared_values);

        #[cfg(not(target_os = "macos"))]
        shared_values
            .dns_monitor
            .set(&self.metadata.interface, dns_config)
            .map_err(BoxedError::new)?;

        #[cfg(target_os = "macos")]
        // We do not want to forward DNS queries to *our* local resolver if we do not run a local
        // DNS resolver.
        if !*LOCAL_DNS_RESOLVER {
            log::debug!("Not enabling local DNS resolver");
            shared_values
                .dns_monitor
                .set(&self.metadata.interface, dns_config)
                .map_err(BoxedError::new)?;
        } else {
            log::debug!("Enabling local DNS resolver");

            // HACK: Ignore AAAA queries when in-tunnel IPv6 is disabled. See documentation in
            // `resolver.rs`.
            #[cfg(target_os = "macos")]
            let filter_out_aaaa = self.metadata.ips.iter().all(|addr| addr.is_ipv4());
            #[cfg(not(target_os = "macos"))]
            let filter_out_aaaa = false;

            // Tell local DNS resolver to start forwarding DNS queries to whatever `dns_config`
            // specifies as DNS.
            shared_values.runtime.block_on(
                shared_values
                    .filtering_resolver
                    .enable_forward(dns_config.addresses().collect(), filter_out_aaaa),
            );
        }

        Ok(())
    }

    fn reset_dns(shared_values: &mut SharedTunnelStateValues) {
        #[cfg(not(target_os = "macos"))]
        if let Err(error) = shared_values.dns_monitor.reset_before_interface_removal() {
            log::error!("{}", error.display_chain_with_msg("Unable to reset DNS"));
        }

        // On macOS, configure only the local DNS resolver
        #[cfg(target_os = "macos")]
        if !*LOCAL_DNS_RESOLVER {
            if let Err(error) = shared_values.dns_monitor.reset_before_interface_removal() {
                log::error!("{}", error.display_chain_with_msg("Unable to reset DNS"));
            }
        } else {
            shared_values
                .runtime
                .block_on(shared_values.filtering_resolver.disable_forward());
        }
    }

    fn reset_routes(shared_values: &mut SharedTunnelStateValues) {
        shared_values.reset_routes();
    }

    fn disconnect(
        self,
        shared_values: &mut SharedTunnelStateValues,
        after_disconnect: AfterDisconnect,
    ) -> EventConsequence {
        Self::reset_dns(shared_values);
        // The routes go once the tunnel has closed (`DisconnectingState`).
        EventConsequence::NewState(DisconnectingState::enter(
            shared_values,
            self.tunnel_close_tx,
            self.tunnel_close_event,
            after_disconnect,
        ))
    }

    fn handle_commands(
        mut self: Box<Self>,
        command: Option<TunnelCommand>,
        shared_values: &mut SharedTunnelStateValues,
    ) -> EventConsequence {
        use self::EventConsequence::*;

        match command {
            Some(TunnelCommand::AllowLan(allow_lan, lan_networks, complete_tx)) => {
                let consequence = if shared_values.set_allow_lan(allow_lan, lan_networks) {
                    {
                        match self.set_firewall_policy(shared_values) {
                            Ok(()) => SameState(self),
                            Err(error) => self.disconnect(
                                shared_values,
                                AfterDisconnect::Block(ErrorStateCause::SetFirewallPolicyError(
                                    error,
                                )),
                            ),
                        }
                    }
                } else {
                    SameState(self)
                };

                let _ = complete_tx.send(());
                consequence
            }
            Some(TunnelCommand::AllowEndpoint(endpoint, tx)) => {
                shared_values.allowed_endpoint = endpoint;
                let _ = tx.send(());
                SameState(self)
            }
            Some(TunnelCommand::Dns(servers, complete_tx)) => {
                let consequence = if shared_values.set_dns_config(servers) {
                    // An include-only tunnel routes its resolvers when it
                    // connects, so new resolvers need a new connection.
                    #[cfg(target_os = "windows")]
                    if shared_values.include_only() {
                        let _ = complete_tx.send(());
                        return self.disconnect(shared_values, AfterDisconnect::Reconnect(0));
                    }
                    {
                        if let Err(error) = self.set_firewall_policy(shared_values) {
                            return self.disconnect(
                                shared_values,
                                AfterDisconnect::Block(ErrorStateCause::SetFirewallPolicyError(
                                    error,
                                )),
                            );
                        }

                        match self.set_dns(shared_values) {
                            Ok(()) => SameState(self),
                            Err(error) => {
                                log::error!(
                                    "{}",
                                    error.display_chain_with_msg("Failed to set DNS")
                                );
                                self.disconnect(
                                    shared_values,
                                    AfterDisconnect::Block(ErrorStateCause::SetDnsError),
                                )
                            }
                        }
                    }
                } else {
                    SameState(self)
                };
                let _ = complete_tx.send(());
                consequence
            }
            Some(TunnelCommand::LockdownMode(lockdown_mode, complete_tx)) => {
                shared_values.set_lockdown_mode(lockdown_mode);
                let _ = complete_tx.send(());
                SameState(self)
            }
            #[cfg(target_os = "macos")]
            Some(TunnelCommand::ReassertFirewall) => {
                shared_values.reassert_firewall();
                SameState(self)
            }
            #[cfg(any(target_os = "macos", target_os = "linux", windows))]
            Some(TunnelCommand::TailnetInterfacesChanged) => {
                match self.set_firewall_policy(shared_values) {
                    Ok(()) => SameState(self),
                    Err(error) => self.disconnect(
                        shared_values,
                        AfterDisconnect::Block(ErrorStateCause::SetFirewallPolicyError(error)),
                    ),
                }
            }
            Some(TunnelCommand::Connectivity(connectivity)) => {
                shared_values.connectivity = connectivity;
                match grace_action(
                    self.tunnel_parameters.is_multi_hop(),
                    self.offline_grace_deadline.is_some(),
                    connectivity.is_offline(),
                ) {
                    GraceAction::Block => self.disconnect(
                        shared_values,
                        AfterDisconnect::Block(ErrorStateCause::IsOffline),
                    ),
                    GraceAction::Arm => {
                        self.offline_grace_deadline =
                            Some(tokio::time::Instant::now() + OFFLINE_GRACE);
                        log::info!(
                            "Offline edge while connected; holding the tunnel for \
                             migration (grace {OFFLINE_GRACE:?})"
                        );
                        SameState(self)
                    }
                    GraceAction::Hold => SameState(self),
                    GraceAction::Cancel => {
                        if self.offline_grace_deadline.take().is_some() {
                            log::info!(
                                "Network restored within the offline grace; tunnel held \
                                 (QUIC migration / supervisor redial takes over)"
                            );
                        }
                        SameState(self)
                    }
                }
            }
            Some(TunnelCommand::Connect) => {
                self.disconnect(shared_values, AfterDisconnect::Reconnect(0))
            }
            Some(TunnelCommand::Disconnect) | None => {
                self.disconnect(shared_values, AfterDisconnect::Nothing)
            }
            Some(TunnelCommand::Block(reason)) => {
                self.disconnect(shared_values, AfterDisconnect::Block(reason))
            }
            #[cfg(windows)]
            Some(TunnelCommand::SetSplitApps(result_tx, apps)) => {
                if shared_values.set_split_apps(apps, result_tx, true) {
                    self.disconnect(shared_values, AfterDisconnect::Reconnect(0))
                } else {
                    SameState(self)
                }
            }
            #[cfg(windows)]
            Some(TunnelCommand::FollowSplitTunnel(report)) => {
                shared_values.follow_split_tunnel(report);
                SameState(self)
            }
            #[cfg(target_os = "linux")]
            Some(TunnelCommand::SetSplitApps(result_tx, apps)) => {
                let mode_changed = shared_values.set_split_apps(apps);
                let _ = result_tx.send(Ok(()));
                if mode_changed {
                    self.disconnect(shared_values, AfterDisconnect::Reconnect(0))
                } else {
                    SameState(self)
                }
            }
            #[cfg(target_os = "macos")]
            Some(TunnelCommand::SetSplitApps(result_tx, apps)) => {
                match shared_values.set_split_apps(apps) {
                    Ok(interface_changed) => {
                        let _ = result_tx.send(Ok(()));

                        if interface_changed
                            && let Err(error) = self.set_firewall_policy(shared_values)
                        {
                            return self.disconnect(
                                shared_values,
                                AfterDisconnect::Block(ErrorStateCause::SetFirewallPolicyError(
                                    error,
                                )),
                            );
                        }
                    }
                    Err(error) => {
                        let cause = ErrorStateCause::from(&error);
                        let _ = result_tx.send(Err(error));
                        return self.disconnect(shared_values, AfterDisconnect::Block(cause));
                    }
                }
                SameState(self)
            }
        }
    }

    fn handle_tunnel_events(
        mut self: Box<Self>,
        event: Option<(TunnelEvent, oneshot::Sender<()>)>,
        shared_values: &mut SharedTunnelStateValues,
    ) -> EventConsequence {
        use self::EventConsequence::*;

        match event {
            Some((TunnelEvent::Down, _)) | None => {
                self.disconnect(shared_values, AfterDisconnect::Reconnect(0))
            }
            Some((TunnelEvent::PeerEndpoints(peers), _applied)) => {
                // The tunnel waits for this event to be handled before it
                // dials the relays it names, so the policy is in place first.
                self.peer_endpoints = peers;
                match self.set_firewall_policy(shared_values) {
                    Ok(()) => SameState(self),
                    Err(error) => self.disconnect(
                        shared_values,
                        AfterDisconnect::Block(ErrorStateCause::SetFirewallPolicyError(error)),
                    ),
                }
            }
            Some((TunnelEvent::Up(new_metadata), _)) => {
                // Mid-session metadata refresh from the tunnel monitor
                // (e.g. the effective-MTU verdict settling once DPLPMTUD
                // converges). Republish Connected with the fresh runtime
                // truth so the daemon recomputes feature indicators; the
                // state itself (firewall, DNS, close plumbing) carries
                // over untouched.
                let mut this = self;
                this.metadata = new_metadata;
                let endpoint = connected_tunnel_endpoint(&this.tunnel_parameters, &this.metadata);
                NewState((this, TunnelStateTransition::Connected(endpoint)))
            }
            Some(_) => SameState(self),
        }
    }

    fn handle_tunnel_close_event(
        self,
        block_reason: Option<ErrorStateCause>,
        shared_values: &mut SharedTunnelStateValues,
    ) -> EventConsequence {
        use self::EventConsequence::*;

        if let Some(block_reason) = block_reason {
            reset_flap_detector();
            Self::reset_dns(shared_values);
            Self::reset_routes(shared_values);
            return NewState(ErrorState::enter(shared_values, block_reason));
        }

        // A close during an offline window is the offline, not a flap:
        // reconnect-churning here would mis-trip the flap detector into
        // `WarrenTunnelFlapping`. `IsOffline` is honest and auto-recovers
        // on the online edge.
        if shared_values.connectivity.is_offline() {
            reset_flap_detector();
            Self::reset_dns(shared_values);
            Self::reset_routes(shared_values);
            return NewState(ErrorState::enter(shared_values, ErrorStateCause::IsOffline));
        }

        // The premature `Up` means most laps drop through here, not
        // `ConnectingState`; both must feed the shared window for the
        // bound to hold. See [`RECENT_RECONNECTS`].
        if note_reconnect_and_is_flapping(Instant::now()) {
            log::error!(
                "Warren tunnel is flapping (>{FLAP_MAX} reconnects within {FLAP_WINDOW:?}); \
                 entering a stable blocked state instead of churning. \
                 Disconnect to clear, then reconnect once the network is stable."
            );
            reset_flap_detector();
            Self::reset_dns(shared_values);
            Self::reset_routes(shared_values);
            return NewState(ErrorState::enter(
                shared_values,
                ErrorStateCause::WarrenTunnelFlapping,
            ));
        }

        log::info!("Tunnel closed. Reconnecting.");
        Self::reset_dns(shared_values);
        Self::reset_routes(shared_values);
        NewState(ConnectingState::enter(shared_values, 0))
    }
}

impl TunnelState for ConnectedState {
    fn handle_event(
        mut self: Box<Self>,
        runtime: &tokio::runtime::Handle,
        commands: &mut TunnelCommandReceiver,
        shared_values: &mut SharedTunnelStateValues,
    ) -> EventConsequence {
        let grace_deadline = self.offline_grace_deadline;
        let result = runtime.block_on(async {
            use futures::FutureExt;
            let grace = async move {
                match grace_deadline {
                    Some(deadline) => tokio::time::sleep_until(deadline).await,
                    None => futures::future::pending::<()>().await,
                }
            }
            .fuse();
            futures::pin_mut!(grace);
            futures::select! {
                command = commands.next() => EventResult::Command(command),
                event = self.tunnel_events.next() => EventResult::Event(event),
                result = &mut self.tunnel_close_event => EventResult::Close(result),
                () = grace => EventResult::OfflineGraceExpired,
            }
        });

        match result {
            EventResult::Command(command) => self.handle_commands(command, shared_values),
            EventResult::Event(event) => self.handle_tunnel_events(event, shared_values),
            EventResult::Close(result) => {
                if result.is_err() {
                    log::warn!("Tunnel monitor thread has stopped unexpectedly");
                }
                let block_reason = result.unwrap_or(None);
                self.handle_tunnel_close_event(block_reason, shared_values)
            }
            EventResult::OfflineGraceExpired => {
                if shared_values.connectivity.is_offline() {
                    log::info!("Offline persisted past the {OFFLINE_GRACE:?} grace; blocking");
                    self.disconnect(
                        shared_values,
                        AfterDisconnect::Block(ErrorStateCause::IsOffline),
                    )
                } else {
                    // The online command can be queued behind the timer:
                    // connectivity is already back, just disarm.
                    self.offline_grace_deadline = None;
                    EventConsequence::SameState(self)
                }
            }
        }
    }
}

#[cfg(test)]
mod connected_endpoint_tests {
    use talpid_tunnel::TunnelMetadata;

    use super::connected_tunnel_endpoint;
    use crate::tunnel_state_machine::backend_params::{BackendParams, WarrenBackendInfo};

    fn warren_info(enable_daita: bool) -> WarrenBackendInfo {
        WarrenBackendInfo {
            exit_candidates: vec!["203.0.113.9:443".parse().unwrap()],
            relay_endpoint: Some("198.51.100.10:443".parse().unwrap()),
            relay_endpoint_v6: None,
            exit_endpoint: None,
            enable_daita,
            single_node: false,
            quantum_resistant: false,
        }
    }

    fn params(enable_daita: bool) -> BackendParams {
        BackendParams::Warren(warren_info(enable_daita))
    }

    fn metadata(daita_active: bool) -> TunnelMetadata {
        TunnelMetadata {
            interface: "utun7".to_owned(),
            ips: vec!["10.66.1.2".parse().unwrap()],
            ipv4_gateway: "10.66.0.1".parse().unwrap(),
            ipv6_gateway: None,
            daita_active,
            effective_mtu: None,
            legs_bonded: 0,
            legs_not_delivering: 0,
            landed_next_hop: None,
            over_carrier: false,
        }
    }

    fn metadata_with_mtu(effective_mtu: Option<u16>) -> TunnelMetadata {
        TunnelMetadata {
            effective_mtu,
            ..metadata(false)
        }
    }

    /// The Connecting transition echoes the REQUESTED setting (negotiation has
    /// not happened yet), but Connected must publish the NEGOTIATED truth from
    /// the tunnel monitor: a requested-but-ungranted DAITA reads false here.
    #[test]
    fn connected_endpoint_reports_negotiated_daita_not_the_request() {
        let endpoint = connected_tunnel_endpoint(&params(true), &metadata(false));
        assert!(
            !endpoint.daita,
            "requested-but-ungranted DAITA must not be published as active"
        );

        let endpoint = connected_tunnel_endpoint(&params(true), &metadata(true));
        assert!(
            endpoint.daita,
            "a granted DAITA must be published as active"
        );
    }

    #[test]
    fn connected_endpoint_carries_the_tunnel_interface() {
        let endpoint = connected_tunnel_endpoint(&params(false), &metadata(false));
        assert_eq!(endpoint.tunnel_interface.as_deref(), Some("utun7"));
    }

    /// The per-leg delivery count is runtime truth from the tunnel monitor, on the
    /// same path as the effective MTU: a mid-session metadata refresh is what
    /// surfaces (or clears) the degraded-bond indicator.
    #[test]
    fn connected_endpoint_carries_the_leg_counts_from_metadata() {
        let endpoint = connected_tunnel_endpoint(&params(false), &metadata(false));
        assert_eq!(
            (endpoint.legs_bonded, endpoint.legs_not_delivering),
            (0, 0),
            "an unsampled tunnel publishes no leg measurement"
        );

        let sampled = TunnelMetadata {
            legs_bonded: 8,
            legs_not_delivering: 3,
            ..metadata(false)
        };
        let endpoint = connected_tunnel_endpoint(&params(false), &sampled);
        assert_eq!(
            (endpoint.legs_bonded, endpoint.legs_not_delivering),
            (8, 3),
            "a sampled bundle width and delivery count must reach the published endpoint"
        );
    }

    /// A live migration moves the session onto another entry with no new
    /// tunnel parameters: the published endpoint names the entry the metadata
    /// says the session landed on, or `warren status -v` keeps naming the one
    /// the tunnel started with (on the bench, the fallback entry for as long as
    /// the run lasted after the return to the pinned one).
    #[test]
    fn connected_endpoint_names_the_entry_a_migration_landed_on() {
        let started = connected_tunnel_endpoint(&params(false), &metadata(false));
        assert_eq!(
            started.entry_endpoint.map(|entry| entry.address),
            Some("198.51.100.10:443".parse().unwrap()),
            "before any migration the entry is the one the tunnel started with"
        );

        let landed = TunnelMetadata {
            landed_next_hop: Some("198.51.100.20:443".parse().unwrap()),
            ..metadata(false)
        };
        let endpoint = connected_tunnel_endpoint(&params(false), &landed);
        assert_eq!(
            endpoint.entry_endpoint.map(|entry| entry.address),
            Some("198.51.100.20:443".parse().unwrap())
        );
        assert_eq!(
            endpoint.endpoint, started.endpoint,
            "the exit endpoint is not the entry's to change"
        );
    }

    /// On a one-node circuit the node the session dials is the published
    /// endpoint itself, and there is no entry to name.
    #[test]
    fn a_one_node_circuit_publishes_the_node_a_migration_landed_on() {
        let one_node = BackendParams::Warren(WarrenBackendInfo {
            single_node: true,
            ..warren_info(false)
        });
        let landed = TunnelMetadata {
            landed_next_hop: Some("198.51.100.30:443".parse().unwrap()),
            ..metadata(false)
        };

        let endpoint = connected_tunnel_endpoint(&one_node, &landed);

        assert_eq!(
            endpoint.endpoint.address,
            "198.51.100.30:443".parse().unwrap()
        );
        assert_eq!(endpoint.entry_endpoint, None);
    }

    /// A network that drops UDP leaves the session up on the TLS-over-TCP
    /// carrier, and `warren status -v` printed `<node>:443/UDP` while every
    /// byte went over TCP. The hop the client dials is the one the carrier
    /// reaches: the node itself of a one-node circuit, the entry of a
    /// two-node one, also after a migration landed it elsewhere.
    #[test]
    fn a_session_on_the_carrier_names_tcp_for_the_hop_it_dials() {
        use talpid_types::net::TransportProtocol;

        let one_node = BackendParams::Warren(WarrenBackendInfo {
            single_node: true,
            ..warren_info(false)
        });
        let on_carrier = TunnelMetadata {
            over_carrier: true,
            ..metadata(false)
        };

        let endpoint = connected_tunnel_endpoint(&one_node, &on_carrier);
        assert_eq!(endpoint.endpoint.protocol, TransportProtocol::Tcp);
        assert_eq!(
            endpoint.endpoint.address,
            "198.51.100.10:443".parse().unwrap()
        );

        let endpoint = connected_tunnel_endpoint(&params(false), &on_carrier);
        assert_eq!(
            endpoint.entry_endpoint.map(|entry| entry.protocol),
            Some(TransportProtocol::Tcp)
        );
        assert_eq!(
            endpoint.endpoint.protocol,
            TransportProtocol::Udp,
            "the carrier reaches the entry only, the exit hop is not its to name"
        );

        let landed = TunnelMetadata {
            landed_next_hop: Some("198.51.100.20:443".parse().unwrap()),
            ..on_carrier
        };
        let endpoint = connected_tunnel_endpoint(&params(false), &landed);
        assert_eq!(
            endpoint.entry_endpoint.map(|entry| entry.protocol),
            Some(TransportProtocol::Tcp)
        );
    }

    #[test]
    fn a_session_on_native_udp_names_udp() {
        use talpid_types::net::TransportProtocol;

        let one_node = BackendParams::Warren(WarrenBackendInfo {
            single_node: true,
            ..warren_info(false)
        });
        let endpoint = connected_tunnel_endpoint(&one_node, &metadata(false));
        assert_eq!(endpoint.endpoint.protocol, TransportProtocol::Udp);
    }

    /// The reduced-MTU verdict is runtime truth from the tunnel monitor: the
    /// Connected endpoint must carry whatever the metadata measured, so a
    /// mid-session metadata refresh can surface (or clear) the indicator.
    #[test]
    fn connected_endpoint_carries_the_effective_mtu_from_metadata() {
        let endpoint = connected_tunnel_endpoint(&params(false), &metadata_with_mtu(None));
        assert_eq!(
            endpoint.effective_mtu, None,
            "a full-MTU path publishes nothing"
        );

        let endpoint = connected_tunnel_endpoint(&params(false), &metadata_with_mtu(Some(1184)));
        assert_eq!(
            endpoint.effective_mtu,
            Some(1184),
            "a reduced-MTU measurement must reach the published endpoint"
        );
    }
}

#[cfg(test)]
mod offline_grace_tests {
    use super::{GraceAction, grace_action};

    #[test]
    fn online_always_cancels() {
        // Whatever the backend and the armed state, an online edge
        // clears the grace: the tunnel survived the window.
        for multi in [false, true] {
            for armed in [false, true] {
                assert_eq!(grace_action(multi, armed, false), GraceAction::Cancel);
            }
        }
    }

    #[test]
    fn single_hop_offline_blocks_immediately() {
        // Single-hop has no migration nor supervisor redial: the
        // pre-grace fail-closed behavior must be preserved verbatim.
        assert_eq!(grace_action(false, false, true), GraceAction::Block);
        assert_eq!(grace_action(false, true, true), GraceAction::Block);
    }

    #[test]
    fn multi_hop_offline_arms_then_holds() {
        assert_eq!(grace_action(true, false, true), GraceAction::Arm);
        assert_eq!(grace_action(true, true, true), GraceAction::Hold);
    }
}

#[cfg(test)]
mod peer_endpoint_tests {
    use futures::StreamExt;
    use futures::channel::{mpsc, oneshot};
    use talpid_tunnel::TunnelMetadata;
    use talpid_types::net::{Endpoint, TransportProtocol};

    use super::ConnectedState;
    use crate::tunnel_state_machine::backend_params::{BackendParams, WarrenBackendInfo};

    fn connected_to_relay(relay: &str) -> ConnectedState {
        let tunnel_parameters = BackendParams::Warren(WarrenBackendInfo {
            exit_candidates: vec!["203.0.113.9:443".parse().unwrap()],
            relay_endpoint: Some(relay.parse().unwrap()),
            relay_endpoint_v6: None,
            exit_endpoint: None,
            enable_daita: false,
            single_node: false,
            quantum_resistant: false,
        });
        let (_events_tx, events) = mpsc::unbounded();
        let (_close_tx, close_event) = oneshot::channel();
        let (tunnel_close_tx, _close_rx) = oneshot::channel();
        ConnectedState {
            metadata: TunnelMetadata {
                interface: "utun7".to_owned(),
                ips: vec!["10.66.1.2".parse().unwrap()],
                ipv4_gateway: "10.66.0.1".parse().unwrap(),
                ipv6_gateway: None,
                daita_active: false,
                effective_mtu: None,
                legs_bonded: 0,
                legs_not_delivering: 0,
                landed_next_hop: None,
                over_carrier: false,
            },
            tunnel_events: events.fuse(),
            peer_endpoints: tunnel_parameters.get_next_hop_endpoints(),
            tunnel_parameters,
            tunnel_close_event: futures::FutureExt::fuse(close_event),
            tunnel_close_tx,
            offline_grace_deadline: None,
        }
    }

    fn udp_and_tcp(addr: &str) -> Vec<Endpoint> {
        let addr = addr.parse().unwrap();
        vec![
            Endpoint::from_socket_address(addr, TransportProtocol::Udp),
            Endpoint::from_socket_address(addr, TransportProtocol::Tcp),
        ]
    }

    fn allowed(state: &ConnectedState) -> Vec<Endpoint> {
        state
            .allowed_peers()
            .into_iter()
            .map(|peer| peer.endpoint)
            .collect()
    }

    /// A migration's overlap dial goes to another relay than the one the
    /// tunnel was started with; a policy built from the parameters alone
    /// drops it, and the session leaves a draining exit only when it closes.
    #[test]
    fn the_connected_policy_lets_the_tunnel_reach_the_relays_it_named() {
        let mut state = connected_to_relay("198.51.100.10:443");

        let mut both = udp_and_tcp("198.51.100.10:443");
        both.extend(udp_and_tcp("198.51.100.20:443"));
        state.peer_endpoints = both.clone();

        assert_eq!(allowed(&state), both);
    }
}
