use std::collections::BTreeSet;
use std::env;
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::ptr;
use std::sync::LazyLock;

use ipnetwork::IpNetwork;
use libc::{c_int, c_void, sysctlbyname};
use pfctl::{DropAction, FilterRuleAction, Ip, Uid};
use talpid_tunnel::TunnelMetadata;
use talpid_types::net::{
    ALLOWED_LAN_MULTICAST_NETS, AllowedEndpoint, AllowedTunnelTraffic, TransportProtocol,
};

use super::tailnet::{self, HostInterface, PassDirection};
use super::{FirewallArguments, FirewallPolicy};

pub use pfctl::Error;

type Result<T> = std::result::Result<T, Error>;

/// TODO(linus): This crate is not supposed to be Mullvad-aware. So at some point this should be
/// replaced by allowing the anchor name to be configured from the public API of this crate.
///
/// Scoped to the product environment: pf has one anchor namespace per machine
/// and the teardown flushes the anchor BY NAME, so a beta daemon sharing
/// prod's anchor would wipe prod's kill-switch rules. Production keeps the
/// bare historical name, otherwise an upgrade would strand its existing rules
/// under a name nothing cleans up any more.
const ANCHOR_NAME: &str = warren_product_env::FIREWALL_ID;

/// If NAT firewall rules should be applied to force Apple services through the tunnel.
///
/// macOS versions 14.6 <= x < 15.1 were affected by a bug where Apple services tried to bypass the
/// tunnel by going out on the physical interface instead. To mitigate this and force all traffic
/// to go through the tunnel we added NAT filtering rules to redirect traffic all deviating traffic
/// to the tunnel.
///
/// This is not something that we deem is necessary otherwise, and as such we disable NAT filtering
/// on macOS versions that are unaffected by this naughty bug, but keep it were it is necessary for
/// Apple services to function properly together with a VPN.
pub static NAT_WORKAROUND: LazyLock<bool> = LazyLock::new(|| {
    use talpid_platform_metadata::MacosVersion;
    let version = MacosVersion::new().expect("Could not detect macOS version");
    let v = |s| MacosVersion::from_raw_version(s).unwrap();
    let apply_workaround = v("14.6") <= version && version < v("15.1");
    if apply_workaround {
        log::debug!("Using NAT redirect workaround");
    };
    apply_workaround
});

pub struct Firewall {
    pf: pfctl::PfCtl,
    pf_was_enabled: Option<bool>,
    rule_logging: RuleLogging,
    last_policy: Option<FirewallPolicy>,
}

impl Firewall {
    pub fn from_args(_args: FirewallArguments) -> Result<Self> {
        Self::new()
    }

    pub fn new() -> Result<Self> {
        // Allows controlling whether firewall rules should log to pflog0. Useful for debugging the
        // rules. The firewall rules can be inspected by running `tcpdump -netttti pflog0`.
        let firewall_debugging = env::var("TALPID_FIREWALL_DEBUG");
        let rule_logging = match firewall_debugging.as_ref().map(String::as_str) {
            Ok("pass") => RuleLogging::Pass,
            Ok("drop") => RuleLogging::Drop,
            Ok("all") => RuleLogging::All,
            Ok(_) | Err(_) => RuleLogging::None,
        };
        log::trace!("Firewall debug log policy: {:?}", rule_logging);

        Ok(Firewall {
            pf: pfctl::PfCtl::new()?,
            pf_was_enabled: None,
            rule_logging,
            last_policy: None,
        })
    }

    pub fn apply_policy(&mut self, policy: FirewallPolicy) -> Result<()> {
        self.enable()?;
        self.add_anchor()?;
        self.set_rules(&policy)?;

        let last_policy = self.last_policy.as_ref();
        let last_redirect_interface = last_policy.and_then(|p| p.redirect_interface());
        let is_toggling_split_tunneling = policy.redirect_interface() != last_redirect_interface;

        if let Err(error) = self.flush_states(&policy, is_toggling_split_tunneling) {
            log::error!("Failed to clear PF connection states: {error}");
        }

        self.last_policy = Some(policy);

        Ok(())
    }

    /// Applies the last policy again if pf lost it, and says whether it had to. Reloading the main
    /// ruleset (`pfctl -f /etc/pf.conf`, which other VPN clients and firewall tools do) drops the
    /// reference to this anchor, and disabling pf drops every rule: either leaves the policy
    /// defined and enforcing nothing, with nothing else here to notice.
    pub fn reassert_policy(&mut self) -> Result<bool> {
        let Some(policy) = self.last_policy.clone() else {
            return Ok(false);
        };
        let was_running = self.is_enabled();
        let anchor_was_gone = self.restore_anchor()?;
        if was_running && !anchor_was_gone {
            return Ok(false);
        }
        log::warn!(
            "pf lost the firewall policy (pf running: {was_running}, anchor referenced: {}); \
             applying it again",
            !anchor_was_gone
        );
        self.pf.try_enable()?;
        self.set_rules(&policy)?;
        // Whatever pf let through while the policy was gone keeps flowing on its states.
        if let Err(error) = self.flush_states(&policy, false) {
            log::error!("Failed to clear PF connection states: {error}");
        }
        Ok(true)
    }

    /// Inserts the references to this anchor that the main ruleset lacks, and says whether any
    /// was missing.
    fn restore_anchor(&mut self) -> Result<bool> {
        let mut kinds = vec![pfctl::AnchorKind::Scrub];
        if *NAT_WORKAROUND {
            kinds.push(pfctl::AnchorKind::Nat);
        }
        kinds.push(pfctl::AnchorKind::Filter);

        let mut missing = false;
        for kind in kinds {
            match self.pf.add_anchor(ANCHOR_NAME, kind) {
                Ok(()) => missing = true,
                Err(error) if error.kind() == pfctl::ErrorKind::StateAlreadyActive => {}
                Err(error) => return Err(error),
            }
        }
        Ok(missing)
    }

    /// Clear PF connection states. That is, forget connections that were previously approved by a
    /// `pass` rule, and force PF to make new verdicts.
    /// PF retains approved connections forever, even after a responsible anchor or rule has been
    /// removed. Therefore, they should be flushed after every state transition to ensure approved
    /// states conform to our desired policy.
    fn flush_states(
        &mut self,
        policy: &FirewallPolicy,
        is_toggling_split_tunneling: bool,
    ) -> Result<()> {
        self.pf
            .get_states()?
            .into_iter()
            .filter(|state| {
                // If we can't parse a state for whatever reason, err on the safe side and keep it
                Self::should_delete_state(policy, state, is_toggling_split_tunneling)
                    .unwrap_or(false)
            })
            .for_each(|state| {
                if let Err(error) = self.pf.kill_state(&state) {
                    log::warn!("Failed to delete PF state: {error}");
                }
            });

        Ok(())
    }

    /// Clearing the VPN server connection seems to interrupt ephemeral key exchange on some
    /// machines, so we kill any state except that one as well as within-tunnel connections that
    /// should still be allowed.
    fn should_delete_state(
        policy: &FirewallPolicy,
        state: &pfctl::State,
        is_toggling_split_tunneling: bool,
    ) -> Result<bool> {
        let allowed_tunnel_traffic = policy.allowed_tunnel_traffic();
        let tunnel_ips = policy
            .tunnel()
            .map(|tunnel| tunnel.ips.as_slice())
            .unwrap_or_default();

        let local_address = state.local_address()?;
        let remote_address = state.remote_address()?;
        let proto = state.proto()?;

        if local_address.ip().is_loopback() || remote_address.ip().is_loopback() {
            // Ignore connections to localhost
            return Ok(false);
        }

        // Socket addresses for Multicast DNS.
        const MDNS_PORT: u16 = 5353;
        if remote_address.port() == MDNS_PORT {
            // Blocking mDNS sometimes causes the tunnel to fail. Seemingly by interferring with
            // configd, mDNSResponder, or another macOS service.
            return Ok(false);
        }

        if policy.allow_lan() {
            let net_is_lan = policy
                .lan_networks()
                .iter()
                .chain(ALLOWED_LAN_MULTICAST_NETS.iter())
                .any(|net| net.contains(remote_address.ip()));
            if net_is_lan {
                // Since LAN traffic is allowed, there's no need to flush these states, and
                // connections initiated before a firewall state change should not be interrupted.
                return Ok(false);
            }
        }

        if let Some(endpoint) = policy.allowed_endpoint() {
            // Keep states to the allowed endpoint.
            // Note that we're not taking into account allowed clients here, because it's highly
            // impractical.
            if endpoint.endpoint.address == remote_address {
                return Ok(false);
            }
        }

        let Some(peers) = policy.peer_endpoints() else {
            // If there's no peer, there's also no tunnel. We have no states to preserve
            return Ok(true);
        };

        // If split tunneling is being turned on/off, ALL in-tunnel states need to be flushed
        // because the state will need to be routed through a different tun device.
        let should_delete =
            if !is_toggling_split_tunneling && tunnel_ips.contains(&local_address.ip()) {
                // Tunnel traffic: Clear states except those allowed in the tunnel.
                // Ephemeral peer exchange becomes unreliable otherwise, when multihop is enabled.
                match allowed_tunnel_traffic {
                    AllowedTunnelTraffic::None => true,
                    AllowedTunnelTraffic::All => false,
                    AllowedTunnelTraffic::One(endpoint) => endpoint.address != remote_address,
                    AllowedTunnelTraffic::Two(endpoint1, endpoint2) => {
                        endpoint1.address != remote_address && endpoint2.address != remote_address
                    }
                }
            } else {
                let mut should_delete = true;
                for peer in peers {
                    let peer = peer.endpoint;

                    // Clear all states except traffic destined for some VPN endpoint.
                    // Ephemeral peer exchange becomes unreliable otherwise.
                    should_delete &=
                        peer.address != remote_address || as_pfctl_proto(peer.protocol) != proto;

                    if !should_delete {
                        break;
                    }
                }
                should_delete
            };

        Ok(should_delete)
    }

    pub fn reset_policy(&mut self) -> Result<()> {
        self.last_policy = None;

        // Implemented this way to not early return on an error.
        // We always want all three methods to run, and then return
        // the first error it encountered, if any.
        self.remove_rules()
            .and(self.remove_anchor())
            .and(self.restore_state())
    }

    fn set_rules(&mut self, policy: &FirewallPolicy) -> Result<()> {
        let mut new_filter_rules = vec![];

        new_filter_rules.append(&mut self.get_allow_loopback_rules()?);
        new_filter_rules.append(&mut self.get_allow_dhcp_client_rules()?);
        new_filter_rules.append(&mut self.get_allow_ndp_rules()?);
        new_filter_rules.append(&mut self.get_policy_specific_rules(policy)?);

        let return_out_rule = self
            .create_rule_builder(FilterRuleAction::Drop(DropAction::Return))
            .direction(pfctl::Direction::Out)
            .quick(true)
            .build()?;
        new_filter_rules.push(return_out_rule);

        let drop_all_rule = self
            .create_rule_builder(FilterRuleAction::Drop(DropAction::Drop))
            .quick(true)
            .build()?;
        new_filter_rules.push(drop_all_rule);

        let mut anchor_change = pfctl::AnchorChange::new();
        anchor_change.set_scrub_rules(Self::get_scrub_rules()?);
        anchor_change.set_filter_rules(new_filter_rules);
        if *NAT_WORKAROUND {
            anchor_change.set_nat_rules(self.get_nat_rules(policy)?);
        } else {
            // Make sure NAT ruleset is empty
            anchor_change.set_nat_rules(vec![]);
        }
        // Make sure redirect ruleset is empty
        anchor_change.set_redirect_rules(vec![]);

        self.pf.set_rules(ANCHOR_NAME, anchor_change)?;

        Ok(())
    }

    fn get_scrub_rules() -> Result<Vec<pfctl::ScrubRule>> {
        // Filter only reassembled packets. Without this, PF will filter based on individual
        // fragments, which may not have complete transport-layer headers.
        let scrub_rule = pfctl::ScrubRuleBuilder::default()
            .action(pfctl::ScrubRuleAction::Scrub)
            .build()?;
        Ok(vec![scrub_rule])
    }

    /// Force all traffic out on the VPN interface (except LAN and some other exceptions).
    ///
    /// Some programs have been shown to bind their sockets directly to the physical network
    /// interface. Their network traffic would be blocked by our existing firewall rules, and
    /// therefore we add a whole slew of redirect rules which redirect these packets to the tunnel
    /// again. These NAT rules are part of the solution, as they fix the source IP address. The
    /// observed perpetrators are various Apple services, e.g. iMessage.
    ///
    /// This workaround is supposedly only needed for clients running macOS [14.6, 15.1).
    /// Apple has acknowleged the issue and released a patch in macOS 15.1:
    /// <https://developer.apple.com/documentation/macos-release-notes/macos-15_1-release-notes#Resolved-Issues>
    ///
    /// If this naughty behavior does not make a comeback, it should be safe to drop these redirect
    /// rules in a future release since they were supposedly not needed until Apple tried to be a
    /// bit too clever.
    fn get_nat_rules(&mut self, policy: &FirewallPolicy) -> Result<Vec<pfctl::NatRule>> {
        let (FirewallPolicy::Connected {
            peer_endpoints,
            tunnel,
            ..
        }
        | FirewallPolicy::Connecting {
            peer_endpoints,
            tunnel: Some(tunnel),
            ..
        }) = policy
        else {
            return Ok(vec![]);
        };

        nat_rules(
            &tunnel.interface,
            &tunnel.ips,
            peer_endpoints
                .iter()
                .map(|peer_endpoint| peer_endpoint.endpoint.address),
            policy.lan_networks(),
            &tailnet::current_coexisting_tailnet_interfaces(Some(&tunnel.interface)),
        )
    }

    fn get_policy_specific_rules(
        &mut self,
        policy: &FirewallPolicy,
    ) -> Result<Vec<pfctl::FilterRule>> {
        match policy {
            FirewallPolicy::Connecting {
                peer_endpoints,
                tunnel,
                allow_lan,
                allowed_endpoint,
                allowed_tunnel_traffic,
                redirect_interface,
                ..
            } => {
                let mut rules = vec![];
                for peer in peer_endpoints {
                    rules.push(self.get_allow_relay_rule(peer)?);
                }
                rules.push(self.get_allowed_endpoint_rule(allowed_endpoint)?);

                if let Some(tunnel) = tunnel {
                    rules.append(&mut self.get_tailnet_rules(&tunnel.interface)?);
                }

                // Important to block DNS after allow relay rule (so the relay can operate
                // over port 53) but before allow LAN (so DNS does not leak to the LAN)
                rules.append(&mut self.get_block_dns_rules()?);

                if let Some(tunnel) = tunnel {
                    match redirect_interface {
                        Some(redirect_interface) => {
                            enable_forwarding();

                            if !allowed_tunnel_traffic.all() {
                                log::warn!(
                                    "Split tunneling does not respect the 'allowed tunnel traffic' setting"
                                );
                            }
                            rules.append(
                                &mut self.get_split_tunnel_rules(
                                    &tunnel.interface,
                                    redirect_interface,
                                )?,
                            );
                        }
                        None => {
                            rules.extend(self.get_allow_tunnel_rules(
                                &tunnel.interface,
                                allowed_tunnel_traffic,
                            )?);
                        }
                    }
                }

                if *allow_lan {
                    rules.append(&mut self.get_allow_lan_rules(policy.lan_networks())?);
                }

                Ok(rules)
            }
            FirewallPolicy::Connected {
                peer_endpoints,
                tunnel,
                allow_lan,
                dns_config,
                redirect_interface,
                ..
            } => {
                let mut rules = vec![];

                // Before every DNS rule: the DNS blocks below refuse port 53 on any interface,
                // and 100.100.100.100:53 on the Tailscale interface is Tailscale's MagicDNS,
                // answered by the Tailscale process itself. It resolves tailnet names only,
                // unless the member configured a Tailscale exit node: then Tailscale forwards
                // other names over the tailnet to that node. Nothing leaves a physical interface
                // in clear.
                rules.append(&mut self.get_tailnet_rules(&tunnel.interface)?);

                for server in super::allowed_tunnel_dns(dns_config) {
                    rules.append(
                        &mut self.get_allow_tunnel_dns_rules_when_connected(tunnel, server)?,
                    );
                }
                for server in dns_config.non_tunnel_config() {
                    rules.append(
                        &mut self.get_allow_local_dns_rules_when_connected(tunnel, *server)?,
                    );
                }

                for peer in peer_endpoints {
                    rules.push(self.get_allow_relay_rule(peer)?);
                }

                // Important to block DNS *before* we allow the tunnel and allow LAN. So DNS
                // can't leak to the wrong IPs in the tunnel or on the LAN.
                //
                // The advanced `allow_external_dns` toggle lets queries reach ANY resolver,
                // but they must still egress through the tunnel (so the exit, not the LAN,
                // resolves them). It is NOT a license to leak DNS to a LAN resolver. Because
                // the rules are `quick` (first match wins), we permit port 53 on the tunnel
                // interface first, then still block port 53 everywhere else: tunnel DNS passes,
                // LAN / physical DNS stays blocked even when `allow_lan` is also on. Without
                // the trailing block, the later `allow_lan` rule would re-open port 53 to the
                // LAN and defeat the toggle's own "reaches the exit through the tunnel" intent.
                if dns_config.allow_external_dns() {
                    rules.append(&mut self.get_allow_tunnel_dns_any_rules(&tunnel.interface)?);
                }
                rules.append(&mut self.get_block_dns_rules()?);

                if *allow_lan {
                    rules.append(&mut self.get_allow_lan_rules(policy.lan_networks())?);
                }

                if let Some(redirect_interface) = redirect_interface {
                    enable_forwarding();

                    rules.append(
                        &mut self.get_split_tunnel_rules(&tunnel.interface, redirect_interface)?,
                    );
                } else {
                    if *NAT_WORKAROUND {
                        rules.push(self.route_everything_to(&tunnel.interface)?);
                    }
                    rules.extend(self.get_allow_tunnel_rules(
                        tunnel.interface.as_str(),
                        &AllowedTunnelTraffic::All,
                    )?);
                }

                Ok(rules)
            }
            FirewallPolicy::Blocked {
                allow_lan,
                allowed_endpoint,
                ..
            } => {
                let mut rules = Vec::new();
                if let Some(allowed_endpoint) = allowed_endpoint {
                    rules.push(self.get_allowed_endpoint_rule(allowed_endpoint)?);
                }

                if *allow_lan {
                    // Important to block DNS before allow LAN (so DNS does not leak to the LAN)
                    rules.append(&mut self.get_block_dns_rules()?);
                    rules.append(&mut self.get_allow_lan_rules(policy.lan_networks())?);
                }

                Ok(rules)
            }
        }
    }

    /// Let the tailnet ranges through on each coexisting Tailscale interface, read from the host
    /// now.
    fn get_tailnet_rules(&self, tunnel_interface: &str) -> Result<Vec<pfctl::FilterRule>> {
        let interfaces = match tailnet::read_host_interfaces() {
            Ok(interfaces) => interfaces,
            Err(error) => {
                // A kill switch that cannot see the interfaces stays closed.
                log::warn!("Failed to read the host interfaces: {error}");
                return Ok(vec![]);
            }
        };
        tailnet_rules(self.rule_logging, &interfaces, Some(tunnel_interface))
    }

    /// Route outbound traffic to the selected interface
    fn route_everything_to(&self, interface: &str) -> Result<pfctl::FilterRule> {
        self.create_rule_builder(FilterRuleAction::Pass)
            .quick(true)
            .direction(pfctl::Direction::Out)
            .route(pfctl::Route::RouteTo(pfctl::PoolAddr::from(
                pfctl::Interface::from(&interface),
            )))
            .keep_state(pfctl::StatePolicy::Keep)
            .tcp_flags(Self::get_tcp_flags())
            .build()
    }

    fn get_allow_local_dns_rules_when_connected(
        &self,
        tunnel: &TunnelMetadata,
        server: IpAddr,
    ) -> Result<Vec<pfctl::FilterRule>> {
        let mut rules = Vec::with_capacity(4);

        // Block requests on the tunnel interface
        let block_tunnel_tcp = self
            .create_rule_builder(FilterRuleAction::Drop(DropAction::Return))
            .direction(pfctl::Direction::Out)
            .quick(true)
            .interface(&tunnel.interface)
            .proto(pfctl::Proto::Tcp)
            .keep_state(pfctl::StatePolicy::None)
            .to(pfctl::Endpoint::new(server, 53))
            .build()?;
        rules.push(block_tunnel_tcp);
        let block_tunnel_udp = self
            .create_rule_builder(FilterRuleAction::Drop(DropAction::Return))
            .direction(pfctl::Direction::Out)
            .quick(true)
            .interface(&tunnel.interface)
            .proto(pfctl::Proto::Udp)
            .keep_state(pfctl::StatePolicy::None)
            .to(pfctl::Endpoint::new(server, 53))
            .build()?;
        rules.push(block_tunnel_udp);

        // Allow requests on other interfaces
        let allow_nontunnel_tcp = self
            .create_rule_builder(FilterRuleAction::Pass)
            .direction(pfctl::Direction::Out)
            .quick(true)
            .proto(pfctl::Proto::Tcp)
            .keep_state(pfctl::StatePolicy::Keep)
            .tcp_flags(Self::get_tcp_flags())
            .to(pfctl::Endpoint::new(server, 53))
            .build()?;
        rules.push(allow_nontunnel_tcp);
        let allow_nontunnel_udp = self
            .create_rule_builder(FilterRuleAction::Pass)
            .direction(pfctl::Direction::Out)
            .quick(true)
            .proto(pfctl::Proto::Udp)
            .keep_state(pfctl::StatePolicy::Keep)
            .to(pfctl::Endpoint::new(server, 53))
            .build()?;
        rules.push(allow_nontunnel_udp);

        Ok(rules)
    }

    fn get_allow_tunnel_dns_rules_when_connected(
        &self,
        tunnel: &TunnelMetadata,
        server: IpAddr,
    ) -> Result<Vec<pfctl::FilterRule>> {
        let mut rules = Vec::with_capacity(2);

        // Allow outgoing requests on the tunnel interface only
        let allow_tunnel_tcp = self
            .create_rule_builder(FilterRuleAction::Pass)
            .direction(pfctl::Direction::Out)
            .quick(true)
            .interface(&tunnel.interface)
            .proto(pfctl::Proto::Tcp)
            .keep_state(pfctl::StatePolicy::Keep)
            .tcp_flags(Self::get_tcp_flags())
            .to(pfctl::Endpoint::new(server, 53))
            .build()?;
        rules.push(allow_tunnel_tcp);
        let allow_tunnel_udp = self
            .create_rule_builder(FilterRuleAction::Pass)
            .direction(pfctl::Direction::Out)
            .quick(true)
            .interface(&tunnel.interface)
            .proto(pfctl::Proto::Udp)
            .to(pfctl::Endpoint::new(server, 53))
            .build()?;
        rules.push(allow_tunnel_udp);

        Ok(rules)
    }

    /// Allow traffic to relay_endpoint on the correct ip/port/protocol, for the root-user only.
    fn get_allow_relay_rule(&self, relay_endpoint: &AllowedEndpoint) -> Result<pfctl::FilterRule> {
        let pfctl_proto = as_pfctl_proto(relay_endpoint.endpoint.protocol);

        let mut builder = self.create_rule_builder(FilterRuleAction::Pass);
        builder
            .direction(pfctl::Direction::Out)
            .to(relay_endpoint.endpoint.address)
            .proto(pfctl_proto)
            .keep_state(pfctl::StatePolicy::Keep)
            .quick(true);

        if !relay_endpoint.clients.allow_all() {
            builder.user(Uid::from(super::ROOT_UID));
        }

        builder.build()
    }

    /// Produces a rule that allows traffic to flow to the API. Allows the app (or other apps if
    /// configured) to reach the API in blocked states.
    fn get_allowed_endpoint_rule(
        &self,
        allowed_endpoint: &AllowedEndpoint,
    ) -> Result<pfctl::FilterRule> {
        let pfctl_proto = as_pfctl_proto(allowed_endpoint.endpoint.protocol);

        let mut rule = self.create_rule_builder(FilterRuleAction::Pass);
        rule.direction(pfctl::Direction::Out)
            .to(allowed_endpoint.endpoint.address)
            .proto(pfctl_proto)
            .keep_state(pfctl::StatePolicy::Keep)
            .quick(true);

        if !allowed_endpoint.clients.allow_all() {
            rule.user(Uid::from(super::ROOT_UID)).build()?;
        }

        rule.build()
    }

    fn get_block_dns_rules(&self) -> Result<Vec<pfctl::FilterRule>> {
        let block_tcp_dns_rule = self
            .create_rule_builder(FilterRuleAction::Drop(DropAction::Return))
            .direction(pfctl::Direction::Out)
            .quick(true)
            .proto(pfctl::Proto::Tcp)
            .to(pfctl::Port::from(53))
            .build()?;
        let block_udp_dns_rule = self
            .create_rule_builder(FilterRuleAction::Drop(DropAction::Return))
            .direction(pfctl::Direction::Out)
            .quick(true)
            .proto(pfctl::Proto::Udp)
            .to(pfctl::Port::from(53))
            .build()?;

        Ok(vec![block_tcp_dns_rule, block_udp_dns_rule])
    }

    /// Allow DNS (port 53, TCP + UDP) out on the tunnel interface only.
    /// Used by the `allow_external_dns` toggle so queries to arbitrary
    /// resolvers reach the exit through the tunnel while a trailing
    /// `get_block_dns_rules` keeps port 53 blocked on every other path
    /// (LAN, physical). Both rule sets are `quick`; this one is installed
    /// first so the tunnel match wins.
    fn get_allow_tunnel_dns_any_rules(
        &self,
        tunnel_interface: &str,
    ) -> Result<Vec<pfctl::FilterRule>> {
        let allow_tcp_dns_rule = self
            .create_rule_builder(FilterRuleAction::Pass)
            .direction(pfctl::Direction::Out)
            .quick(true)
            .interface(tunnel_interface)
            .proto(pfctl::Proto::Tcp)
            .to(pfctl::Port::from(53))
            .keep_state(pfctl::StatePolicy::Keep)
            .tcp_flags(Self::get_tcp_flags())
            .build()?;
        let allow_udp_dns_rule = self
            .create_rule_builder(FilterRuleAction::Pass)
            .direction(pfctl::Direction::Out)
            .quick(true)
            .interface(tunnel_interface)
            .proto(pfctl::Proto::Udp)
            .to(pfctl::Port::from(53))
            .keep_state(pfctl::StatePolicy::Keep)
            .build()?;
        Ok(vec![allow_tcp_dns_rule, allow_udp_dns_rule])
    }

    fn get_allow_tunnel_rules(
        &self,
        tunnel_interface: &str,
        allowed_traffic: &AllowedTunnelTraffic,
    ) -> Result<Vec<pfctl::FilterRule>> {
        self.get_allow_tunnel_rules_inner(tunnel_interface, allowed_traffic, Self::get_tcp_flags())
    }

    fn get_allow_tunnel_rules_inner(
        &self,
        tunnel_interface: &str,
        allowed_traffic: &AllowedTunnelTraffic,
        tcp_flags: pfctl::TcpFlags,
    ) -> Result<Vec<pfctl::FilterRule>> {
        let mut base_rule = &mut self.create_rule_builder(FilterRuleAction::Pass);
        base_rule
            .quick(true)
            .interface(tunnel_interface)
            .keep_state(pfctl::StatePolicy::Keep)
            .tcp_flags(tcp_flags);

        Ok(match allowed_traffic {
            AllowedTunnelTraffic::One(endpoint) => {
                let pfctl_proto = as_pfctl_proto(endpoint.protocol);
                base_rule = base_rule.to(endpoint.address).proto(pfctl_proto);
                vec![base_rule.build()?]
            }
            AllowedTunnelTraffic::Two(endpoint1, endpoint2) => {
                let mut rules = Vec::with_capacity(2);

                let pfctl_proto = as_pfctl_proto(endpoint1.protocol);
                base_rule = base_rule.to(endpoint1.address).proto(pfctl_proto);
                rules.push(base_rule.build()?);

                let pfctl_proto = as_pfctl_proto(endpoint2.protocol);
                base_rule = base_rule.to(endpoint2.address).proto(pfctl_proto);
                rules.push(base_rule.build()?);

                rules
            }
            AllowedTunnelTraffic::All => {
                vec![base_rule.build()?]
            }
            AllowedTunnelTraffic::None => {
                vec![]
            }
        })
    }

    fn get_allow_loopback_rules(&self) -> Result<Vec<pfctl::FilterRule>> {
        let lo0_rule = self
            .create_rule_builder(FilterRuleAction::Pass)
            .quick(true)
            .interface("lo0")
            .keep_state(pfctl::StatePolicy::Keep)
            .build()?;
        Ok(vec![lo0_rule])
    }

    fn get_allow_lan_rules(&self, lan_networks: &[IpNetwork]) -> Result<Vec<pfctl::FilterRule>> {
        allow_lan_rules(self.rule_logging, lan_networks)
    }

    fn get_split_tunnel_rules(
        &self,
        from_interface: &str,
        to_interface: &str,
    ) -> Result<Vec<pfctl::FilterRule>> {
        let tunnel_rule = self
            .create_rule_builder(FilterRuleAction::Pass)
            .quick(true)
            .direction(pfctl::Direction::In)
            .keep_state(pfctl::StatePolicy::None)
            .interface(from_interface)
            .build()?;
        let allow_rule = self
            .create_rule_builder(FilterRuleAction::Pass)
            .quick(true)
            .direction(pfctl::Direction::Out)
            .keep_state(pfctl::StatePolicy::Keep)
            .interface(to_interface)
            .build()?;
        let redir_rule = self.route_everything_to(to_interface)?;
        Ok(vec![tunnel_rule, allow_rule, redir_rule])
    }

    fn get_allow_dhcp_client_rules(&self) -> Result<Vec<pfctl::FilterRule>> {
        let mut dhcp_rule_builder = self.create_rule_builder(FilterRuleAction::Pass);
        dhcp_rule_builder.quick(true).proto(pfctl::Proto::Udp);

        let mut rules = Vec::new();

        // DHCPv4
        dhcp_rule_builder.af(pfctl::AddrFamily::Ipv4);
        let allow_outgoing_dhcp_v4 = dhcp_rule_builder
            .direction(pfctl::Direction::Out)
            .from(pfctl::Port::from(super::DHCPV4_CLIENT_PORT))
            .to(pfctl::Endpoint::new(
                Ipv4Addr::BROADCAST,
                pfctl::Port::from(super::DHCPV4_SERVER_PORT),
            ))
            .build()?;
        let allow_incoming_dhcp_v4 = dhcp_rule_builder
            .direction(pfctl::Direction::In)
            .from(pfctl::Port::from(super::DHCPV4_SERVER_PORT))
            .to(pfctl::Port::from(super::DHCPV4_CLIENT_PORT))
            .build()?;
        rules.push(allow_outgoing_dhcp_v4);
        rules.push(allow_incoming_dhcp_v4);

        // DHCPv6
        dhcp_rule_builder.af(pfctl::AddrFamily::Ipv6);
        for dhcpv6_server in super::DHCPV6_SERVER_ADDRS {
            let allow_outgoing_dhcp_v6 = dhcp_rule_builder
                .direction(pfctl::Direction::Out)
                .from(pfctl::Endpoint::new(
                    IpNetwork::V6(super::IPV6_LINK_LOCAL),
                    pfctl::Port::from(super::DHCPV6_CLIENT_PORT),
                ))
                .to(pfctl::Endpoint::new(
                    dhcpv6_server,
                    pfctl::Port::from(super::DHCPV6_SERVER_PORT),
                ))
                .build()?;
            rules.push(allow_outgoing_dhcp_v6);
        }
        let allow_incoming_dhcp_v6 = dhcp_rule_builder
            .direction(pfctl::Direction::In)
            .from(pfctl::Endpoint::new(
                pfctl::Ip::from(IpNetwork::V6(super::IPV6_LINK_LOCAL)),
                pfctl::Port::from(super::DHCPV6_SERVER_PORT),
            ))
            .to(pfctl::Endpoint::new(
                pfctl::Ip::from(IpNetwork::V6(super::IPV6_LINK_LOCAL)),
                pfctl::Port::from(super::DHCPV6_CLIENT_PORT),
            ))
            .build()?;
        rules.push(allow_incoming_dhcp_v6);

        Ok(rules)
    }

    fn get_allow_ndp_rules(&self) -> Result<Vec<pfctl::FilterRule>> {
        let mut ndp_rule_builder = self.create_rule_builder(FilterRuleAction::Pass);
        ndp_rule_builder
            .quick(true)
            .af(pfctl::AddrFamily::Ipv6)
            .proto(pfctl::Proto::IcmpV6);

        Ok(vec![
            // Outgoing router solicitation to `ff02::2`
            ndp_rule_builder
                .clone()
                .direction(pfctl::Direction::Out)
                .icmp_type(pfctl::IcmpType::Icmp6(pfctl::Icmp6Type::RouterSol))
                .to(super::ROUTER_SOLICITATION_OUT_DST_ADDR)
                .build()?,
            // Incoming router advertisement from `fe80::/10`
            ndp_rule_builder
                .clone()
                .direction(pfctl::Direction::In)
                .icmp_type(pfctl::IcmpType::Icmp6(pfctl::Icmp6Type::RouterAdv))
                .from(pfctl::Ip::from(IpNetwork::V6(super::IPV6_LINK_LOCAL)))
                .build()?,
            // Incoming Redirect from `fe80::/10`
            ndp_rule_builder
                .clone()
                .direction(pfctl::Direction::In)
                .icmp_type(pfctl::IcmpType::Icmp6(pfctl::Icmp6Type::Redir))
                .from(pfctl::Ip::from(IpNetwork::V6(super::IPV6_LINK_LOCAL)))
                .build()?,
            // Outgoing neighbor solicitation to `ff02::1:ff00:0/104` and `fe80::/10`
            ndp_rule_builder
                .clone()
                .direction(pfctl::Direction::Out)
                .icmp_type(pfctl::IcmpType::Icmp6(pfctl::Icmp6Type::NeighbrSol))
                .to(pfctl::Ip::from(IpNetwork::V6(
                    super::SOLICITED_NODE_MULTICAST,
                )))
                .build()?,
            ndp_rule_builder
                .clone()
                .direction(pfctl::Direction::Out)
                .icmp_type(pfctl::IcmpType::Icmp6(pfctl::Icmp6Type::NeighbrSol))
                .to(pfctl::Ip::from(IpNetwork::V6(super::IPV6_LINK_LOCAL)))
                .build()?,
            // Incoming neighbor solicitation from `fe80::/10`
            ndp_rule_builder
                .clone()
                .direction(pfctl::Direction::In)
                .icmp_type(pfctl::IcmpType::Icmp6(pfctl::Icmp6Type::NeighbrSol))
                .from(pfctl::Ip::from(IpNetwork::V6(super::IPV6_LINK_LOCAL)))
                .build()?,
            // Outgoing neighbor advertisement to fe80::/10`
            ndp_rule_builder
                .clone()
                .direction(pfctl::Direction::Out)
                .icmp_type(pfctl::IcmpType::Icmp6(pfctl::Icmp6Type::NeighbrAdv))
                .to(pfctl::Ip::from(IpNetwork::V6(super::IPV6_LINK_LOCAL)))
                .build()?,
            // Incoming neighbor advertisement from anywhere
            ndp_rule_builder
                .clone()
                .direction(pfctl::Direction::In)
                .icmp_type(pfctl::IcmpType::Icmp6(pfctl::Icmp6Type::NeighbrAdv))
                .build()?,
        ])
    }

    fn create_rule_builder(&self, action: FilterRuleAction) -> pfctl::FilterRuleBuilder {
        rule_builder(self.rule_logging, action)
    }

    fn get_tcp_flags() -> pfctl::TcpFlags {
        pfctl::TcpFlags::new(
            &[pfctl::TcpFlag::Syn],
            &[pfctl::TcpFlag::Syn, pfctl::TcpFlag::Ack],
        )
    }

    fn remove_rules(&mut self) -> Result<()> {
        self.remove_rules_named(ANCHOR_NAME)
    }

    fn remove_rules_named(&mut self, anchor: &str) -> Result<()> {
        // remove_anchor() does not deactivate active rules
        self.pf.flush_rules(anchor, pfctl::RulesetKind::Filter)?;
        self.pf.flush_rules(anchor, pfctl::RulesetKind::Nat)?;
        self.pf.flush_rules(anchor, pfctl::RulesetKind::Redirect)?;
        self.pf.flush_rules(anchor, pfctl::RulesetKind::Scrub)?;
        Ok(())
    }

    fn enable(&mut self) -> Result<()> {
        if self.pf_was_enabled.is_none() {
            self.pf_was_enabled = Some(self.is_enabled());
        }
        self.pf.try_enable()
    }

    fn is_enabled(&mut self) -> bool {
        // If we can't know for sure whether pf is enabled or not, err on the side of caution and
        // return false.
        self.pf
            .is_enabled()
            .inspect_err(|err| log::error!("Unable to determine if pf is enabled: {err}"))
            .unwrap_or(false)
    }

    fn restore_state(&mut self) -> Result<()> {
        match self.pf_was_enabled.take() {
            Some(true) => Ok(self.pf.try_enable()?),
            Some(false) => Ok(self.pf.try_disable()?),
            None => Ok(()),
        }
    }

    fn add_anchor(&mut self) -> Result<()> {
        self.pf
            .try_add_anchor(ANCHOR_NAME, pfctl::AnchorKind::Scrub)?;
        if *NAT_WORKAROUND {
            self.pf
                .try_add_anchor(ANCHOR_NAME, pfctl::AnchorKind::Nat)?;
        }
        self.pf
            .try_add_anchor(ANCHOR_NAME, pfctl::AnchorKind::Filter)?;
        Ok(())
    }

    /// Recovery: drop the pf anchor of EVERY product environment.
    ///
    /// [`Self::reset_policy`] only clears this build's anchor, so a block left
    /// by another environment (or by an install that has since been replaced)
    /// keeps dropping traffic with nothing left on the machine that knows how
    /// to remove it.
    pub fn reset_policy_all_generations(&mut self) -> Result<()> {
        self.last_policy = None;
        let mut first_error = None;

        for env in warren_product_env::ALL {
            // Sweep every environment before reporting: stopping at the first
            // failure would leave the remaining anchors blocking.
            // Removing an anchor leaves its rules active, so they go first.
            let flushed = self.remove_rules_named(env.firewall_id());
            let removed = self.remove_anchor_named(env.firewall_id());
            if let Err(error) = flushed.and(removed) {
                first_error.get_or_insert(error);
            }
        }

        let restored = self.restore_state();

        match first_error {
            Some(error) => Err(error),
            None => restored,
        }
    }

    fn remove_anchor(&mut self) -> Result<()> {
        self.remove_anchor_named(ANCHOR_NAME)
    }

    fn remove_anchor_named(&mut self, anchor: &str) -> Result<()> {
        self.pf
            .try_remove_anchor(anchor, pfctl::AnchorKind::Scrub)?;
        // Opportunistically remove Nat anchor.
        // This won't fail because `try_remove_anchor` promises to convert
        // `pfctl::Error::AnchorDoesNotExist` to an `Ok(())` value.
        self.pf.try_remove_anchor(anchor, pfctl::AnchorKind::Nat)?;
        self.pf
            .try_remove_anchor(anchor, pfctl::AnchorKind::Redirect)?;
        self.pf
            .try_remove_anchor(anchor, pfctl::AnchorKind::Filter)?;
        Ok(())
    }
}

fn as_pfctl_proto(protocol: TransportProtocol) -> pfctl::Proto {
    match protocol {
        TransportProtocol::Udp => pfctl::Proto::Udp,
        TransportProtocol::Tcp => pfctl::Proto::Tcp,
    }
}

fn rule_builder(rule_logging: RuleLogging, action: FilterRuleAction) -> pfctl::FilterRuleBuilder {
    let mut builder = pfctl::FilterRuleBuilder::default();
    builder.action(action);
    let rule_log = pfctl::RuleLog::IncludeMatchingState;
    let do_log = match action {
        FilterRuleAction::Pass => {
            matches!(rule_logging, RuleLogging::All | RuleLogging::Pass)
        }
        FilterRuleAction::Drop(..) => {
            matches!(rule_logging, RuleLogging::All | RuleLogging::Drop)
        }
    };
    if do_log {
        builder.log(rule_log);
    }
    builder
}

/// The rules that let "Local network sharing" traffic bypass the tunnel: to and from each of
/// `lan_networks`, out to the fixed multicast ranges, and DHCP.
fn allow_lan_rules(
    rule_logging: RuleLogging,
    lan_networks: &[IpNetwork],
) -> Result<Vec<pfctl::FilterRule>> {
    let mut rules = vec![];
    for &net in lan_networks {
        let mut builder = rule_builder(rule_logging, FilterRuleAction::Pass);
        builder.quick(true);
        let allow_out = builder
            .direction(pfctl::Direction::Out)
            .from(pfctl::Ip::Any)
            .keep_state(pfctl::StatePolicy::Keep)
            .to(pfctl::Ip::from(net))
            .build()?;
        let allow_in = builder
            .direction(pfctl::Direction::In)
            .from(pfctl::Ip::from(net))
            .to(pfctl::Ip::Any)
            .build()?;
        rules.push(allow_out);
        rules.push(allow_in);
    }
    for multicast_net in ALLOWED_LAN_MULTICAST_NETS {
        let allow_multicast_out = rule_builder(rule_logging, FilterRuleAction::Pass)
            .quick(true)
            .direction(pfctl::Direction::Out)
            .to(pfctl::Ip::from(multicast_net))
            .build()?;
        rules.push(allow_multicast_out);
    }

    let dhcpv4_out = rule_builder(rule_logging, FilterRuleAction::Pass)
        .quick(true)
        .direction(pfctl::Direction::Out)
        .af(pfctl::AddrFamily::Ipv4)
        .proto(pfctl::Proto::Udp)
        .from(pfctl::Port::from(super::DHCPV4_SERVER_PORT))
        .to(pfctl::Port::from(super::DHCPV4_CLIENT_PORT))
        .build()?;
    let dhcpv4_in = rule_builder(rule_logging, FilterRuleAction::Pass)
        .quick(true)
        .direction(pfctl::Direction::In)
        .proto(pfctl::Proto::Udp)
        .from(pfctl::Port::from(super::DHCPV4_CLIENT_PORT))
        .to(pfctl::Endpoint::new(
            Ipv4Addr::BROADCAST,
            pfctl::Port::from(super::DHCPV4_SERVER_PORT),
        ))
        .build()?;
    rules.push(dhcpv4_out);
    rules.push(dhcpv4_in);

    Ok(rules)
}

/// The NAT rules of the macOS [14.6, 15.1) workaround, see [`Firewall::get_nat_rules`].
///
/// A coexisting Tailscale interface is exempt: masquerading its packets to the tunnel address
/// would rewrite the tailnet source addresses, and no peer would recognize them.
fn nat_rules(
    tunnel_interface: &str,
    tunnel_ips: &[IpAddr],
    peers: impl IntoIterator<Item = SocketAddr>,
    lan_networks: &[IpNetwork],
    tailnet_interfaces: &BTreeSet<String>,
) -> Result<Vec<pfctl::NatRule>> {
    let mut rules = vec![];

    // no nat from/to localhost
    let no_nat_localhost = pfctl::NatRuleBuilder::default()
        .interface("lo0")
        .action(pfctl::NatRuleAction::NoNat)
        .build()?;
    rules.push(no_nat_localhost);

    // no nat to LAN nets
    for net in lan_networks.iter().chain(ALLOWED_LAN_MULTICAST_NETS.iter()) {
        let rule = pfctl::NatRuleBuilder::default()
            .action(pfctl::NatRuleAction::NoNat)
            .to(pfctl::Ip::from(*net))
            .build()?;
        rules.push(rule);
    }

    // no nat to [vpn ip]
    for peer in peers {
        let no_nat_to_vpn_server = pfctl::NatRuleBuilder::default()
            .action(pfctl::NatRuleAction::NoNat)
            .to(peer)
            .build()?;
        rules.push(no_nat_to_vpn_server);
    }

    // no nat on [tun interface]
    let no_nat_on_tun = pfctl::NatRuleBuilder::default()
        .action(pfctl::NatRuleAction::NoNat)
        .interface(tunnel_interface)
        .build()?;
    rules.push(no_nat_on_tun);

    // no nat on [tailnet interfaces]
    for interface in tailnet_interfaces {
        let no_nat_on_tailnet = pfctl::NatRuleBuilder::default()
            .action(pfctl::NatRuleAction::NoNat)
            .interface(interface.as_str())
            .build()?;
        rules.push(no_nat_on_tailnet);
    }

    // Masquerade other traffic via VPN utun
    for ip in tunnel_ips {
        // nat from {inet,inet6} any to any -> [tun ip]
        let nat_primary_to_tun = pfctl::NatRuleBuilder::default()
            .action(pfctl::NatRuleAction::Nat {
                nat_to: pfctl::NatEndpoint::from(pfctl::Ip::from(*ip)),
            })
            .from(Ip::Net(match ip {
                IpAddr::V4(_) => "0.0.0.0/0".parse().unwrap(),
                IpAddr::V6(_) => "::/0".parse().unwrap(),
            }))
            .build()?;
        rules.push(nat_primary_to_tun);
    }

    Ok(rules)
}

/// The rules that let a coexisting Tailscale interface carry its tailnet traffic while the tunnel
/// is up: to and from the two tailnet ranges, on that interface only. What enters the interface is
/// encrypted by the Tailscale process, whose own sockets are filtered like any other.
///
/// `interfaces` is the host as read by [`tailnet::read_host_interfaces`], and `own_interface` the
/// Warren tunnel's, which is never one of them.
fn tailnet_rules(
    rule_logging: RuleLogging,
    interfaces: &[HostInterface],
    own_interface: Option<&str>,
) -> Result<Vec<pfctl::FilterRule>> {
    let coexisting = tailnet::coexisting_tailnet_interfaces(interfaces, own_interface);
    tailnet::tailnet_passes(&coexisting)
        .into_iter()
        .map(|pass| {
            let mut builder = rule_builder(rule_logging, FilterRuleAction::Pass);
            builder
                .quick(true)
                .interface(pass.interface.as_str())
                .keep_state(pfctl::StatePolicy::Keep);
            match pass.direction {
                PassDirection::Out => builder
                    .direction(pfctl::Direction::Out)
                    .to(pfctl::Ip::from(pass.net)),
                PassDirection::In => builder
                    .direction(pfctl::Direction::In)
                    .from(pfctl::Ip::from(pass.net)),
            };
            builder.build()
        })
        .collect()
}

#[derive(Debug, Copy, Clone, Eq, PartialEq, Hash)]
enum RuleLogging {
    None,
    Pass,
    Drop,
    All,
}

fn enable_forwarding() {
    if let Err(error) = enable_forwarding_for_family(true) {
        log::error!("Failed to enable forwarding (IPv4): {error}");
    }
    if let Err(error) = enable_forwarding_for_family(false) {
        log::error!("Failed to enable forwarding (IPv6): {error}");
    }
}

fn enable_forwarding_for_family(ipv4: bool) -> io::Result<()> {
    if ipv4 {
        log::trace!("Enabling forwarding (IPv4)");
    } else {
        log::trace!("Enabling forwarding (IPv6)");
    }

    let mut val: c_int = 1;

    let option = if ipv4 {
        c"net.inet.ip.forwarding"
    } else {
        c"net.inet6.ip6.forwarding"
    };

    // SAFETY: The strings are null-terminated.
    let result = unsafe {
        sysctlbyname(
            option.as_ptr(),
            ptr::null_mut(),
            ptr::null_mut(),
            (&raw mut val).cast::<c_void>(),
            std::mem::size_of_val(&val),
        )
    };
    if result != 0 {
        return Err(io::Error::from_raw_os_error(result));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn net(s: &str) -> IpNetwork {
        s.parse().expect("valid network literal")
    }

    fn pass_out_to(network: IpNetwork) -> pfctl::FilterRule {
        let mut builder = rule_builder(RuleLogging::None, FilterRuleAction::Pass);
        builder
            .quick(true)
            .direction(pfctl::Direction::Out)
            .from(pfctl::Ip::Any)
            .keep_state(pfctl::StatePolicy::Keep)
            .to(pfctl::Ip::from(network))
            .build()
            .expect("valid rule")
    }

    /// A network the user added (the Mycelium overlay here) is reachable
    /// outside the tunnel, which is the whole point of customising the list.
    #[test]
    fn lan_rules_pass_a_user_added_network() {
        let rules = allow_lan_rules(RuleLogging::None, &[net("400::/7")]).expect("rules build");
        assert!(rules.contains(&pass_out_to(net("400::/7"))));
    }

    /// A built-in range the user removed stays behind the kill switch.
    #[test]
    fn lan_rules_do_not_pass_a_removed_default_network() {
        let rules =
            allow_lan_rules(RuleLogging::None, &[net("192.168.0.0/16")]).expect("rules build");
        assert!(rules.contains(&pass_out_to(net("192.168.0.0/16"))));
        assert!(!rules.contains(&pass_out_to(net("10.0.0.0/8"))));
    }

    fn host(name: &str, up: bool, addresses: &[&str]) -> HostInterface {
        HostInterface {
            name: name.to_owned(),
            up,
            tunnel: name.starts_with("utun"),
            addresses: addresses.iter().map(|a| a.parse().unwrap()).collect(),
        }
    }

    fn tailnet_pass(
        interface: &str,
        direction: pfctl::Direction,
        network: &str,
    ) -> pfctl::FilterRule {
        let mut builder = rule_builder(RuleLogging::None, FilterRuleAction::Pass);
        builder
            .quick(true)
            .interface(interface)
            .keep_state(pfctl::StatePolicy::Keep)
            .direction(direction);
        match direction {
            pfctl::Direction::Out => builder.to(pfctl::Ip::from(net(network))),
            _ => builder.from(pfctl::Ip::from(net(network))),
        };
        builder.build().expect("valid rule")
    }

    /// The reported case: Tailscale on utun13 next to the Warren tunnel on utun14.
    #[test]
    fn a_tailscale_interface_gets_exactly_its_four_scoped_rules() {
        let interfaces = [
            host("en0", true, &["192.168.1.20"]),
            host("utun13", true, &["100.106.181.5", "fd7a:115c:a1e0::5"]),
            host("utun14", true, &["10.66.0.2"]),
        ];

        let rules =
            tailnet_rules(RuleLogging::None, &interfaces, Some("utun14")).expect("rules build");

        assert_eq!(rules.len(), 4);
        for (direction, network) in [
            (pfctl::Direction::Out, "100.64.0.0/10"),
            (pfctl::Direction::In, "100.64.0.0/10"),
            (pfctl::Direction::Out, "fd7a:115c:a1e0::/48"),
            (pfctl::Direction::In, "fd7a:115c:a1e0::/48"),
        ] {
            assert!(rules.contains(&tailnet_pass("utun13", direction, network)));
        }
    }

    #[test]
    fn a_tailscale_interface_holding_only_its_ula_still_gets_the_four_rules() {
        let interfaces = [host("utun13", true, &["fd7a:115c:a1e0::5"])];

        let rules =
            tailnet_rules(RuleLogging::None, &interfaces, Some("utun14")).expect("rules build");

        assert_eq!(rules.len(), 4);
        assert!(rules.contains(&tailnet_pass(
            "utun13",
            pfctl::Direction::In,
            "100.64.0.0/10"
        )));
    }

    /// NetBird and Cloudflare WARP put CGNAT addresses on their utun. Tailscale's rules opening
    /// there would let the peers of those overlays in.
    #[test]
    fn a_utun_with_only_a_cgnat_address_gets_no_rule() {
        let interfaces = [
            host("utun8", true, &["100.64.12.9"]),
            host("utun9", true, &["100.96.0.3"]),
        ];

        let rules =
            tailnet_rules(RuleLogging::None, &interfaces, Some("utun14")).expect("rules build");

        assert!(rules.is_empty());
    }

    #[test]
    fn nothing_that_does_not_qualify_gets_a_rule() {
        let interfaces = [
            host("utun14", true, &["100.64.0.9"]),
            host("utun13", false, &["100.106.181.5", "fd7a:115c:a1e0::5"]),
            host("en0", true, &["100.72.3.4", "fd7a:115c:a1e0::4"]),
            host("utun8", true, &["100.64.12.9"]),
            host("utun3", true, &["10.8.0.2", "fe80::2"]),
        ];

        let rules =
            tailnet_rules(RuleLogging::None, &interfaces, Some("utun14")).expect("rules build");

        assert!(rules.is_empty());
    }

    /// The rules are the passes and nothing more: every interface they name is a tunnel device
    /// and no rule reaches an unrestricted or foreign destination.
    #[test]
    fn tailnet_rules_never_open_a_physical_interface_or_a_foreign_range() {
        let interfaces = [
            host("en0", true, &["100.72.3.4"]),
            host("utun13", true, &["100.106.181.5", "fd7a:115c:a1e0::5"]),
            host("utun15", true, &["fd7a:115c:a1e0::7"]),
        ];

        let rules =
            tailnet_rules(RuleLogging::None, &interfaces, Some("utun14")).expect("rules build");

        let mut expected = Vec::new();
        for interface in ["utun13", "utun15"] {
            for network in ["100.64.0.0/10", "fd7a:115c:a1e0::/48"] {
                expected.push(tailnet_pass(interface, pfctl::Direction::Out, network));
                expected.push(tailnet_pass(interface, pfctl::Direction::In, network));
            }
        }
        assert_eq!(rules.len(), expected.len());
        for rule in &rules {
            assert!(expected.contains(rule), "unexpected rule: {rule:?}");
        }
    }

    fn no_nat_on(interface: &str) -> pfctl::NatRule {
        pfctl::NatRuleBuilder::default()
            .action(pfctl::NatRuleAction::NoNat)
            .interface(interface)
            .build()
            .expect("valid rule")
    }

    fn masquerade_to(ip: &str) -> pfctl::NatRule {
        pfctl::NatRuleBuilder::default()
            .action(pfctl::NatRuleAction::Nat {
                nat_to: pfctl::NatEndpoint::from(pfctl::Ip::from(ip.parse::<IpAddr>().unwrap())),
            })
            .from(Ip::Net("0.0.0.0/0".parse().unwrap()))
            .build()
            .expect("valid rule")
    }

    fn workaround_rules(tailnet: &[&str]) -> Vec<pfctl::NatRule> {
        let tailnet = tailnet.iter().map(|n| (*n).to_owned()).collect();
        nat_rules(
            "utun14",
            &["10.66.0.2".parse().unwrap()],
            ["203.0.113.7:443".parse().unwrap()],
            &[net("192.168.0.0/16")],
            &tailnet,
        )
        .expect("rules build")
    }

    /// Masquerading a tailnet packet to the tunnel address would rewrite its source, which is
    /// what keeps the tailnet broken on macOS 14.6 to 15.0.
    #[test]
    fn the_nat_workaround_exempts_a_tailnet_interface_before_it_masquerades() {
        let rules = workaround_rules(&["utun13"]);

        let exempt = rules
            .iter()
            .position(|rule| *rule == no_nat_on("utun13"))
            .expect("the tailnet interface is exempt");
        let masquerade = rules
            .iter()
            .position(|rule| *rule == masquerade_to("10.66.0.2"))
            .expect("the tunnel address masquerades");
        assert!(exempt < masquerade);
    }

    #[test]
    fn the_nat_workaround_exempts_only_the_interfaces_it_is_given() {
        let without = workaround_rules(&[]);
        let with = workaround_rules(&["utun13"]);

        assert!(!without.contains(&no_nat_on("utun13")));
        assert_eq!(with.len(), without.len() + 1);
        assert!(without.contains(&no_nat_on("utun14")));
        assert!(without.contains(&masquerade_to("10.66.0.2")));
    }
}

/// [`Firewall::reassert_policy`] against the kernel's pf: run as root. The policy is a connected
/// one whose "tunnel" is the interface of the default route, with any resolver allowed through
/// it, so the machine keeps its network while the tests run.
#[cfg(test)]
mod reassert_kernel_tests {
    use super::*;
    use std::net::Ipv4Addr;
    use std::process::Command;
    use talpid_dns::DnsConfig;

    fn output_of(program: &str, args: &[&str]) -> String {
        let output = Command::new(program).args(args).output().unwrap();
        assert!(output.status.success(), "{program} {args:?}");
        String::from_utf8_lossy(&output.stdout).into_owned()
    }

    fn default_interface() -> String {
        output_of("route", &["-n", "get", "default"])
            .lines()
            .find_map(|line| line.trim().strip_prefix("interface: "))
            .expect("a default route")
            .to_owned()
    }

    fn anchor_referenced() -> bool {
        output_of("pfctl", &["-sr"]).contains(&format!("anchor \"{ANCHOR_NAME}\""))
    }

    fn pf_running() -> bool {
        output_of("pfctl", &["-s", "info"]).contains("Status: Enabled")
    }

    fn connected_through_the_default_interface() -> FirewallPolicy {
        FirewallPolicy::Connected {
            peer_endpoints: vec![],
            tunnel: TunnelMetadata {
                interface: default_interface(),
                ips: vec![IpAddr::V4(Ipv4Addr::new(10, 66, 0, 2))],
                ipv4_gateway: Ipv4Addr::new(10, 66, 0, 1),
                ipv6_gateway: None,
                daita_active: false,
                effective_mtu: None,
                legs_bonded: 0,
                legs_not_delivering: 0,
                landed_next_hop: None,
                over_carrier: false,
            },
            allow_lan: false,
            lan_networks: vec![],
            dns_config: DnsConfig::default()
                .allow_external_dns(true)
                .resolve(&[IpAddr::V4(Ipv4Addr::new(10, 66, 0, 1))], 53),
            redirect_interface: None,
        }
    }

    #[test]
    #[ignore = "needs root; reloads /etc/pf.conf"]
    fn a_reloaded_main_ruleset_gets_the_policy_back() {
        let mut firewall = Firewall::new().unwrap();
        firewall
            .apply_policy(connected_through_the_default_interface())
            .unwrap();
        let armed = anchor_referenced();

        output_of("pfctl", &["-f", "/etc/pf.conf"]);
        let lost = !anchor_referenced();
        let reasserted = firewall.reassert_policy().unwrap();
        let back = anchor_referenced();
        let reasserted_twice = firewall.reassert_policy().unwrap();

        firewall.reset_policy().unwrap();
        assert!(armed, "the policy never referenced its anchor");
        assert!(
            lost,
            "reloading pf.conf kept the anchor: nothing was tested"
        );
        assert!(
            reasserted && back,
            "the anchor stayed out of the main ruleset"
        );
        assert!(!reasserted_twice, "an armed policy was applied again");
    }

    /// The content-blocking resolvers sit inside 10/8, which a shared LAN opens: the only pass
    /// naming one must be the DNS pass on the tunnel interface.
    #[test]
    #[ignore = "needs root; applies a connected policy"]
    fn a_content_blocking_resolver_is_passed_on_the_tunnel_interface_only() {
        use talpid_types::net::{BLOCK_ADS, BLOCK_TRACKERS, content_blocking_resolver};
        let resolver = content_blocking_resolver(BLOCK_ADS | BLOCK_TRACKERS).unwrap();
        let tunnel_interface = default_interface();
        let mut policy = connected_through_the_default_interface();
        if let FirewallPolicy::Connected { dns_config, .. } = &mut policy {
            *dns_config = DnsConfig::from_addresses(&[IpAddr::V4(resolver)], &[])
                .resolve(&[IpAddr::V4(Ipv4Addr::new(10, 66, 0, 1))], 53);
        }
        let mut firewall = Firewall::new().unwrap();
        firewall.apply_policy(policy).unwrap();

        let rules = output_of("pfctl", &["-a", ANCHOR_NAME, "-sr"]);

        firewall.reset_policy().unwrap();
        let passes: Vec<&str> = rules
            .lines()
            .filter(|rule| rule.starts_with("pass") && rule.contains(&resolver.to_string()))
            .collect();
        assert!(!passes.is_empty(), "no pass for the resolver:\n{rules}");
        // pfctl names the port from the services database when it can.
        let dns_port = |rule: &str| rule.contains("port = 53") || rule.contains("port = domain");
        for pass in passes {
            assert!(
                pass.contains(&format!(" on {tunnel_interface} ")) && dns_port(pass),
                "a pass for the resolver beside the tunnel's DNS: {pass}"
            );
        }
    }

    #[test]
    #[ignore = "needs root; disables pf"]
    fn a_disabled_pf_is_enabled_again() {
        let mut firewall = Firewall::new().unwrap();
        firewall
            .apply_policy(connected_through_the_default_interface())
            .unwrap();

        output_of("pfctl", &["-d"]);
        let stopped = !pf_running();
        let reasserted = firewall.reassert_policy().unwrap();
        let running = pf_running();

        firewall.reset_policy().unwrap();
        assert!(stopped, "pfctl -d left pf running: nothing was tested");
        assert!(reasserted && running, "pf stayed disabled");
    }

    #[test]
    #[ignore = "needs root; loads a rule into another environment's anchor"]
    fn recovery_empties_every_environments_anchor() {
        let other = warren_product_env::ALL
            .iter()
            .map(|env| env.firewall_id())
            .find(|anchor| *anchor != ANCHOR_NAME)
            .unwrap();
        let mut load = Command::new("pfctl")
            .args(["-a", other, "-f", "-"])
            .stdin(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        std::io::Write::write_all(
            load.stdin.as_mut().unwrap(),
            b"block drop out quick proto tcp to 192.0.2.77\n",
        )
        .unwrap();
        assert!(load.wait().unwrap().success());
        let loaded = !output_of("pfctl", &["-a", other, "-sr"]).trim().is_empty();

        let mut firewall = Firewall::new().unwrap();
        firewall.reset_policy_all_generations().unwrap();
        let left = output_of("pfctl", &["-a", other, "-sr"]);

        assert!(loaded, "the stand-in rule never loaded: nothing was tested");
        assert!(
            left.trim().is_empty(),
            "rules left active in {other}: {left}"
        );
    }

    #[test]
    fn nothing_is_reasserted_before_a_policy_is_applied() {
        // `last_policy` is checked before pf is touched, so this needs no root.
        let Ok(mut firewall) = Firewall::new() else {
            return;
        };

        assert!(!firewall.reassert_policy().unwrap());
    }
}
