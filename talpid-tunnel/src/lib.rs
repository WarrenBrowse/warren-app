use std::{
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
    path::Path,
    sync::{Arc, Mutex},
};

#[cfg(windows)]
#[path = "windows.rs"]
pub mod network_interface;

pub mod tun_provider;
use futures::{
    SinkExt,
    channel::{
        mpsc::UnboundedSender,
        oneshot::{self, Sender},
    },
};
use talpid_routing::RouteManagerHandle;
use talpid_types::net::{AllowedTunnelTraffic, Endpoint};
use tun_provider::TunProvider;

/// Size of IPv4 header in bytes
pub const IPV4_HEADER_SIZE: u16 = 20;
/// Size of IPv6 header in bytes
pub const IPV6_HEADER_SIZE: u16 = 40;
/// WireGuard overhead. Size of UDP header, plus header and footer of a WireGuard data packet.
pub const WIREGUARD_HEADER_SIZE: u16 = 8 + 32;
/// Size of ICMP header in bytes
pub const ICMP_HEADER_SIZE: u16 = 8;
/// Smallest allowed MTU for IPv4 in bytes
pub const MIN_IPV4_MTU: u16 = 576;
/// Smallest allowed MTU for IPv6 in bytes
pub const MIN_IPV6_MTU: u16 = 1280;

/// Arguments for creating a tunnel.
pub struct TunnelArgs<'a> {
    /// Tokio runtime handle.
    pub runtime: tokio::runtime::Handle,
    /// Resource directory path.
    pub resource_dir: &'a Path,
    /// Callback function called when an event happens.
    pub event_hook: EventHook,
    /// Receiver oneshot channel for closing the tunnel.
    pub tunnel_close_rx: oneshot::Receiver<()>,
    /// Mutex to tunnel provider.
    pub tun_provider: Arc<Mutex<TunProvider>>,
    /// Connection retry attempts.
    pub retry_attempt: u32,
    /// Route manager handle.
    pub route_manager: RouteManagerHandle,
}

#[derive(Clone)]
pub struct EventHook {
    event_tx: UnboundedSender<(TunnelEvent, Sender<()>)>,
}

impl EventHook {
    pub fn new(event_tx: UnboundedSender<(TunnelEvent, Sender<()>)>) -> Self {
        Self { event_tx }
    }

    pub async fn on_event(&mut self, event: TunnelEvent) {
        let (tx, rx) = oneshot::channel::<()>();
        if let Ok(()) = self.event_tx.send((event, tx)).await {
            let _ = rx.await;
        }
    }
}

/// Information about a VPN tunnel.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub struct TunnelMetadata {
    /// The name of the device which the tunnel is running on.
    pub interface: String,
    /// The local IPs on the tunnel interface.
    pub ips: Vec<IpAddr>,
    /// The IP to the default gateway on the tunnel interface.
    pub ipv4_gateway: Ipv4Addr,
    /// The IP to the IPv6 default gateway on the tunnel interface.
    pub ipv6_gateway: Option<Ipv6Addr>,
    /// Whether the DAITA defense is actually running on this tunnel, as
    /// negotiated with (or granted by) the server for this session. This is
    /// the runtime truth the Connected state publishes, as opposed to the
    /// requested setting: a user-facing "DAITA on" claim must come from here.
    pub daita_active: bool,
    /// Largest inner packet the tunnel can currently carry in one datagram,
    /// set only when it is BELOW the TUN MTU (reduced-MTU underlay: train or
    /// satellite backhaul, nested tunnel). `None` means the path fits the
    /// default. Measured after DPLPMTUD settles, so the first `Up` always
    /// carries `None`; a later metadata refresh publishes the verdict.
    pub effective_mtu: Option<u16>,
    /// Number of transport legs the tunnel currently bonds. `0` means no
    /// measurement: the first `Up` carries it, as does any tunnel type that
    /// does not bond. A later metadata refresh publishes the sampled width.
    pub legs_bonded: u8,
    /// How many of those legs do not deliver: the latest in-tunnel probe sweep
    /// did not hear them, or they kept sending while receiving nothing back
    /// over the last sampling interval. Only meaningful alongside a non-zero
    /// `legs_bonded`. An indicator: the tunnel takes no action on it.
    pub legs_not_delivering: u8,
    /// The relay the session enters through since a live migration moved it
    /// off the one the tunnel was started with. `None` while it is on that
    /// one: the tunnel parameters name it.
    pub landed_next_hop: Option<std::net::SocketAddr>,
    /// The session reaches its next hop over the TLS-over-TCP carrier rather
    /// than native UDP: a network that drops UDP leaves the tunnel up on TCP,
    /// and every published view of the relay must then name TCP.
    pub over_carrier: bool,
}

impl TunnelMetadata {
    /// Return a copy of all gateway addresses
    pub fn gateways(&self) -> Vec<IpAddr> {
        let mut addrs = vec![self.ipv4_gateway.into()];
        if let Some(gateway) = self.ipv6_gateway {
            addrs.push(gateway.into());
        }
        addrs
    }
}

/// Possible events from the VPN tunnel and the child process managing it.
#[derive(Debug, Clone, Eq, PartialEq, Hash)]
pub enum TunnelEvent {
    /// Sent when the tunnel fails to connect due to an authentication error.
    AuthFailed(Option<String>),
    /// Sent when the tunnel interface has been created, before routes are set up.
    InterfaceUp(TunnelMetadata, AllowedTunnelTraffic),
    /// Sent when the tunnel comes up and is ready for traffic.
    Up(TunnelMetadata),
    /// Sent when the tunnel goes down, but before destroying the tunnel device.
    Down,
    /// Sent while connected, when the tunnel is about to dial other relays
    /// than the one it was started with, or has moved to one: the relay
    /// endpoints it may reach outside the tunnel from now on, replacing the
    /// ones its parameters named.
    PeerEndpoints(Vec<Endpoint>),
}
