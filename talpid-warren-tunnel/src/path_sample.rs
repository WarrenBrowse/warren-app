//! What the post-connect sampler republishes about the live path.
//!
//! The tunnel's first `Up` carries what was known at the handshake; the path
//! keeps changing under a Connected tunnel (DPLPMTUD settles, a migration
//! lands the session on another entry, a redial after a silence puts it on
//! the TLS-over-TCP carrier or brings it back to UDP). The sampler compares
//! one [`PathSample`] whole against the last one it published, so a field
//! added here is republished without touching the comparison.

use std::net::SocketAddr;

use talpid_tunnel::TunnelMetadata;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PathSample {
    /// The reduced-MTU verdict (`TunnelMetadata::effective_mtu`).
    pub effective_mtu: Option<u16>,
    /// The relay a live migration landed the session on.
    pub landed_next_hop: Option<SocketAddr>,
    /// The session rides the TLS-over-TCP carrier.
    pub over_carrier: bool,
}

impl PathSample {
    /// The sample `metadata` already publishes, which the sampler starts from.
    pub(crate) fn published_by(metadata: &TunnelMetadata) -> Self {
        Self {
            effective_mtu: metadata.effective_mtu,
            landed_next_hop: metadata.landed_next_hop,
            over_carrier: metadata.over_carrier,
        }
    }

    /// `base` refreshed with this sample and the debounced leg counts.
    pub(crate) fn refresh(self, base: &TunnelMetadata, legs: (u8, u8)) -> TunnelMetadata {
        let (legs_bonded, legs_not_delivering) = legs;
        TunnelMetadata {
            effective_mtu: self.effective_mtu,
            landed_next_hop: self.landed_next_hop,
            over_carrier: self.over_carrier,
            legs_bonded,
            legs_not_delivering,
            ..base.clone()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn up(over_carrier: bool) -> TunnelMetadata {
        TunnelMetadata {
            interface: "warren0".to_owned(),
            ips: vec!["10.66.1.2".parse().unwrap()],
            ipv4_gateway: "10.66.0.1".parse().unwrap(),
            ipv6_gateway: None,
            daita_active: false,
            effective_mtu: None,
            legs_bonded: 0,
            legs_not_delivering: 0,
            landed_next_hop: None,
            over_carrier,
        }
    }

    /// A redial that puts a UDP session on the carrier, within the same
    /// tunnel, is a change the sampler republishes, and the refreshed
    /// metadata says so: `warren status -v` kept naming UDP otherwise.
    #[test]
    fn a_session_moved_onto_the_carrier_is_republished_as_such() {
        let started = up(false);
        let published = PathSample::published_by(&started);
        let now = PathSample {
            over_carrier: true,
            ..published
        };

        assert_ne!(now, published);
        assert!(now.refresh(&started, (1, 0)).over_carrier);
    }

    #[test]
    fn a_session_back_on_udp_is_republished_as_such() {
        let started = up(true);
        let published = PathSample::published_by(&started);
        let now = PathSample {
            over_carrier: false,
            ..published
        };

        assert_ne!(now, published);
        assert!(!now.refresh(&started, (1, 0)).over_carrier);
    }

    /// A tunnel that came up on the carrier announced it in its first `Up`:
    /// the same reading is no change.
    #[test]
    fn a_carrier_session_still_on_the_carrier_is_no_change() {
        let started = up(true);

        assert_eq!(
            PathSample {
                effective_mtu: None,
                landed_next_hop: None,
                over_carrier: true,
            },
            PathSample::published_by(&started)
        );
    }

    #[test]
    fn a_refresh_carries_the_measurements_and_keeps_the_rest() {
        let started = up(false);
        let sample = PathSample {
            effective_mtu: Some(1184),
            landed_next_hop: Some("198.51.100.20:443".parse().unwrap()),
            over_carrier: true,
        };

        let refreshed = sample.refresh(&started, (8, 3));

        assert_eq!(refreshed.effective_mtu, Some(1184));
        assert_eq!(
            refreshed.landed_next_hop,
            Some("198.51.100.20:443".parse().unwrap())
        );
        assert_eq!(
            (refreshed.legs_bonded, refreshed.legs_not_delivering),
            (8, 3)
        );
        assert_eq!(refreshed.interface, started.interface);
        assert_eq!(refreshed.ips, started.ips);
    }
}
