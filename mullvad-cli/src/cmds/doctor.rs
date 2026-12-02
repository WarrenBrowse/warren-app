//! `warren doctor`: one flat pass over what the daemon already knows.
//!
//! # Why
//!
//! A tunnel that is up but wrong looks exactly like a healthy one from every
//! surface a user can reach: the app says Connected and shows the same feature
//! chips. The facts that would settle it (the bundle width, which legs
//! deliver, the carrier bind verdict remembered for this network, whether the
//! host holds two interfaces on one LAN) all exist inside the daemon and none
//! of them had a way out.
//!
//! Each line reports what was OBSERVED. Where the observation does not support
//! a conclusion, the line says so instead of inventing one: an absent leg
//! count is "not measured", never "healthy".

use anyhow::Result;
use futures::StreamExt;
use mullvad_management_interface::MullvadProxyClient;
use mullvad_types::states::TunnelState;
use mullvad_types::warren_diagnostics::CarrierVerdictKind;
use talpid_types::net::TunnelEndpoint;

/// How a probe came out. Ordering IS the severity ranking: the run's verdict is
/// the worst status it produced.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Status {
    /// Observed, and the observation is what it should be.
    Ok,
    /// Observed, and it is neither good nor bad on its own.
    Info,
    /// Observed something that degrades the connection without breaking it.
    Warn,
    /// The probe could not be answered at all.
    Fail,
}

impl Status {
    /// Fixed width so the probe column lines up whatever the statuses are.
    const fn token(self) -> &'static str {
        match self {
            Status::Ok => "OK  ",
            Status::Info => "INFO",
            Status::Warn => "WARN",
            Status::Fail => "FAIL",
        }
    }
}

/// Process exit code for a run: 0 when nothing worse than an observation came
/// out, 1 on a degradation, 2 when a probe could not be answered. Distinct
/// codes so a script can tell "your tunnel is degraded" from "I could not look".
fn exit_code(statuses: &[Status]) -> i32 {
    match statuses.iter().max() {
        Some(Status::Fail) => 2,
        Some(Status::Warn) => 1,
        _ => 0,
    }
}

fn probe_line(status: Status, probe: &str, observation: &str) -> String {
    format!("{}  {probe:<22}{observation}", status.token())
}

/// Compact age, so a cached verdict's staleness is readable at a glance.
fn format_age(seconds: u64) -> String {
    match seconds {
        s if s < 60 => format!("{s}s"),
        s if s < 3_600 => format!("{}m", s / 60),
        s if s < 86_400 => format!("{}h", s / 3_600),
        s => format!("{}d", s / 86_400),
    }
}

#[derive(Default)]
struct Report {
    statuses: Vec<Status>,
}

impl Report {
    fn push(&mut self, status: Status, probe: &str, observation: impl AsRef<str>) {
        println!("{}", probe_line(status, probe, observation.as_ref()));
        self.statuses.push(status);
    }
}

pub async fn run() -> Result<()> {
    let mut report = Report::default();

    let mut client = match MullvadProxyClient::new().await {
        Ok(client) => {
            report.push(Status::Ok, "daemon", "reachable over the management socket");
            client
        }
        Err(error) => {
            report.push(Status::Fail, "daemon", format!("not reachable: {error}"));
            finish(&report);
        }
    };

    let tunnel_up = match client.get_tunnel_state().await {
        Ok(state) => {
            report_tunnel_state(&mut report, &state);
            state.is_connected()
        }
        Err(error) => {
            report.push(
                Status::Fail,
                "tunnel state",
                format!("could not be read: {error}"),
            );
            false
        }
    };

    match client.get_warren_pin_fallback_active().await {
        Ok(active) => {
            let (status, observation) = pin_fallback_observation(active, tunnel_up);
            report.push(status, "chosen location", observation);
        }
        Err(error) => report.push(
            Status::Fail,
            "chosen location",
            format!("could not be read: {error}"),
        ),
    }

    match client.get_feature_indicators().await {
        Ok(indicators) if indicators.is_empty() => {
            report.push(Status::Info, "features", "none active")
        }
        Ok(indicators) => report.push(Status::Info, "features", indicators.to_string()),
        Err(error) => report.push(
            Status::Fail,
            "features",
            format!("could not be read: {error}"),
        ),
    }

    match client.get_warren_diagnostics().await {
        Ok(diagnostics) => {
            report.push(
                Status::Info,
                "requested legs",
                format!(
                    "{} parallel connections requested for the next connect",
                    diagnostics.requested_n_connections
                ),
            );
            match diagnostics.carrier_verdict {
                Some(verdict) => {
                    let age = format_age(verdict.age_seconds);
                    let ttl = format_age(verdict.ttl_seconds);
                    match verdict.kind {
                        CarrierVerdictKind::BindOk => report.push(
                            Status::Ok,
                            "carrier bind",
                            format!(
                                "the bound carrier egressed on this network \
                                 (measured {age} ago, kept for {ttl})"
                            ),
                        ),
                        CarrierVerdictKind::RouteOnly => report.push(
                            Status::Warn,
                            "carrier bind",
                            format!(
                                "the bind black-holed on this network, so connects use the \
                                 wider carrier route exception (measured {age} ago, kept for \
                                 {ttl})"
                            ),
                        ),
                    }
                }
                None => report.push(
                    Status::Info,
                    "carrier bind",
                    "no verdict cached for the current network",
                ),
            }
            let (status, observation) = clock_observation(diagnostics.server_clock_offset_secs);
            report.push(status, "clock", observation);
            if diagnostics.dual_homed_interfaces.len() >= 2 {
                report.push(
                    Status::Warn,
                    "dual-homed host",
                    format!(
                        "{} reach the default gateway's subnet, so the LAN picks which one \
                         carries the tunnel's replies and part of the downlink can be dropped",
                        diagnostics.dual_homed_interfaces.join(" and ")
                    ),
                );
            } else {
                report.push(
                    Status::Info,
                    "dual-homed host",
                    "the daemon reported no second interface on the default gateway's subnet",
                );
            }
        }
        Err(error) => report.push(
            Status::Fail,
            "diagnostics",
            format!("could not be read: {error}"),
        ),
    }

    // The daemon backs this stream with a `watch` channel, so its first item
    // is the current snapshot.
    let first_status = match client.nat_pmp_status_updates().await {
        Ok(mut stream) => stream.next().await.transpose(),
        Err(error) => Err(error),
    };
    match first_status {
        Ok(status) => {
            let mappings = status.map(|status| status.mappings).unwrap_or_default();
            for (status, observation) in forward_holder_observations(&mappings) {
                report.push(status, "port forwarding", observation);
            }
        }
        Err(error) => report.push(
            Status::Fail,
            "port forwarding",
            format!("could not be read: {error}"),
        ),
    }

    finish(&report);
}

/// The row for the location the user chose: under maintenance, the circuit
/// runs through another country, which is a degradation the user did not ask
/// for even though the tunnel is up. Said only of a Connected tunnel, where
/// the desktop app shows its notice.
fn pin_fallback_observation(active: bool, tunnel_up: bool) -> (Status, String) {
    if !tunnel_up {
        return (
            Status::Info,
            "no connection, so none runs outside it".to_owned(),
        );
    }
    if active {
        (
            Status::Warn,
            "its servers are under maintenance; the connection runs through another country \
             until they are back"
                .to_owned(),
        )
    } else {
        (
            Status::Info,
            "no maintenance reported for the location you chose".to_owned(),
        )
    }
}

/// The row for this machine's clock against the Warren servers'. Past half a
/// minute the daemon moves every signed stamp by the offset, which covers a
/// drift the servers would otherwise refuse, but only up to a point, and the
/// fix that lasts is the system's automatic time.
fn clock_observation(offset_secs: Option<i64>) -> (Status, String) {
    match offset_secs {
        None => (
            Status::Info,
            "not measured yet (no server answer read since the daemon started)".to_owned(),
        ),
        Some(offset) if offset.unsigned_abs() <= 30 => (
            Status::Ok,
            format!("within {} s of the Warren servers", offset.unsigned_abs()),
        ),
        Some(offset) => {
            let direction = if offset < 0 { "ahead of" } else { "behind" };
            (
                Status::Warn,
                format!(
                    "this machine is {} s {direction} the Warren servers; turn on automatic \
                     date and time",
                    offset.unsigned_abs()
                ),
            )
        }
    }
}

fn report_tunnel_state(report: &mut Report, state: &TunnelState) {
    let (endpoint, location, status, label) = match state {
        TunnelState::Connected {
            endpoint, location, ..
        } => (endpoint, location.as_ref(), Status::Ok, "connected"),
        TunnelState::Connecting {
            endpoint, location, ..
        } => (endpoint, location.as_ref(), Status::Info, "connecting"),
        TunnelState::Disconnected { .. } => {
            report.push(Status::Info, "tunnel state", "disconnected");
            return;
        }
        TunnelState::Disconnecting(_) => {
            report.push(Status::Info, "tunnel state", "disconnecting");
            return;
        }
        TunnelState::Error(error) => {
            report.push(
                Status::Fail,
                "tunnel state",
                format!("error state: {}", error.cause()),
            );
            return;
        }
    };

    // The relay HOSTNAME, not its address: it names the same machine for an
    // operator without putting an endpoint in output a user is likely to paste
    // into a support thread.
    let relay = location
        .and_then(|location| location.hostname.clone())
        .unwrap_or_else(|| "unknown relay".to_owned());
    report.push(
        status,
        "tunnel state",
        format!("{label} via {relay} ({})", endpoint.tunnel_type),
    );

    match endpoint.effective_mtu {
        Some(mtu) => report.push(
            Status::Warn,
            "path MTU",
            format!("the live path carries at most {mtu} bytes of inner packet, below the tunnel default"),
        ),
        None => report.push(
            Status::Info,
            "path MTU",
            "no reduction measured on the live path",
        ),
    }

    let (status, observation) = bonded_legs_observation(endpoint);
    report.push(status, "bonded legs", observation);
}

/// The bonded-legs line. A leg counts as delivering only on the probe
/// evidence the tunnel monitor publishes: a leg's QUIC counters keep climbing
/// on the exit's acknowledgements while the exit drops every frame it carries.
fn bonded_legs_observation(endpoint: &TunnelEndpoint) -> (Status, String) {
    let bonded = endpoint.legs_bonded;
    if bonded == 0 {
        return (
            Status::Info,
            "not measured yet (in-tunnel probes measure every leg, and their first round \
             lands a few seconds after connecting)"
                .to_owned(),
        );
    }
    match endpoint.legs_not_delivering {
        0 => (
            Status::Ok,
            format!(
                "{bonded} bonded, all {bonded} delivering (each got the latest in-tunnel probe \
                 through the exit)"
            ),
        ),
        not_delivering => (
            Status::Warn,
            format!(
                "{bonded} bonded, {} delivering ({not_delivering} got no in-tunnel probe through \
                 the exit, or kept sending while receiving nothing back)",
                bonded.saturating_sub(not_delivering)
            ),
        ),
    }
}

/// Print the verdict and leave with the matching code.
fn finish(report: &Report) -> ! {
    let code = exit_code(&report.statuses);
    println!();
    println!(
        "{}",
        match code {
            0 => "Nothing observed to be wrong.",
            1 => "Something is degraded; the WARN lines say what was observed.",
            _ => "A probe could not be answered; the FAIL lines say which.",
        }
    );
    // `println!` writes through a line-buffered handle, so every line above has
    // already left the process by the time this runs.
    std::process::exit(code)
}

/// The rows for the port forwarding rules whose port an application that
/// cannot answer on it holds. `host_tells` is whether this system can say
/// who holds a port at all: where it cannot, no row claims that nobody does.
fn forward_holder_observations(
    mappings: &[mullvad_management_interface::types::nat_pmp_status::Mapping],
) -> Vec<(Status, String)> {
    use mullvad_management_interface::types::nat_pmp_status::mapping::Holders;
    if mappings.is_empty() {
        return vec![(Status::Info, "no port forwarding rule".to_owned())];
    }
    let held: Vec<_> = mappings
        .iter()
        .filter_map(super::port_forward::held_outside_line)
        .map(|line| (Status::Warn, line))
        .collect();
    if !held.is_empty() {
        return held;
    }
    let holders = |wanted: Holders| mappings.iter().any(|m| m.holders == wanted as i32);
    let observation = if holders(Holders::Withheld) {
        "who holds a forwarded port is not shown to this account"
    } else if holders(Holders::Untold) {
        "this system does not tell which application holds a forwarded port"
    } else {
        "no rule's port is held by an application outside the tunnel"
    };
    vec![(Status::Info, observation.to_owned())]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_clock_off_by_more_than_the_correction_ignores_is_a_warning_that_says_which_way() {
        let (status, observation) = clock_observation(Some(-91));
        assert_eq!(status, Status::Warn);
        assert!(observation.contains("91 s ahead"), "{observation}");

        let (status, observation) = clock_observation(Some(300));
        assert_eq!(status, Status::Warn);
        assert!(observation.contains("300 s behind"), "{observation}");
    }

    #[test]
    fn a_clock_within_half_a_minute_of_the_servers_is_fine() {
        assert_eq!(clock_observation(Some(-2)).0, Status::Ok);
        assert_eq!(clock_observation(Some(30)).0, Status::Ok);
    }

    #[test]
    fn a_clock_the_daemon_never_read_is_not_called_right() {
        let (status, observation) = clock_observation(None);
        assert_eq!(status, Status::Info);
        assert!(observation.contains("not measured"), "{observation}");
    }

    #[test]
    fn a_chosen_location_under_maintenance_is_a_warning_that_says_where_traffic_goes() {
        let (status, observation) = pin_fallback_observation(true, true);
        assert_eq!(status, Status::Warn);
        assert!(observation.contains("under maintenance"), "{observation}");
        assert!(observation.contains("another country"), "{observation}");
    }

    #[test]
    fn a_chosen_location_in_service_is_only_an_observation() {
        let (status, observation) = pin_fallback_observation(false, true);
        assert_eq!(status, Status::Info);
        assert!(!observation.contains("another country"), "{observation}");
    }

    #[test]
    fn no_tunnel_means_no_claim_about_where_it_runs() {
        let (status, observation) = pin_fallback_observation(true, false);
        assert_eq!(status, Status::Info);
        assert!(!observation.contains("another country"), "{observation}");
    }

    #[test]
    fn a_clean_run_exits_zero() {
        assert_eq!(exit_code(&[Status::Ok, Status::Info, Status::Ok]), 0);
    }

    #[test]
    fn a_degradation_exits_one_and_an_unanswerable_probe_exits_two() {
        assert_eq!(exit_code(&[Status::Ok, Status::Warn, Status::Info]), 1);
        assert_eq!(exit_code(&[Status::Ok, Status::Warn, Status::Fail]), 2);
    }

    #[test]
    fn an_empty_run_exits_zero() {
        assert_eq!(exit_code(&[]), 0);
    }

    #[test]
    fn every_status_token_has_the_same_width() {
        let widths: Vec<usize> = [Status::Ok, Status::Info, Status::Warn, Status::Fail]
            .iter()
            .map(|status| status.token().len())
            .collect();
        assert!(
            widths.iter().all(|width| *width == widths[0]),
            "a ragged status column defeats the point of a fixed token: {widths:?}"
        );
    }

    #[test]
    fn a_probe_line_starts_with_its_status_and_names_the_probe() {
        let line = probe_line(Status::Warn, "bonded legs", "8 bonded, 7 delivering");
        assert!(line.starts_with("WARN"), "{line}");
        assert!(line.contains("bonded legs"), "{line}");
        assert!(line.ends_with("8 bonded, 7 delivering"), "{line}");
    }

    fn endpoint(legs_bonded: u8, legs_not_delivering: u8) -> TunnelEndpoint {
        TunnelEndpoint {
            endpoint: talpid_types::net::Endpoint {
                address: "198.51.100.1:443".parse().unwrap(),
                protocol: talpid_types::net::TransportProtocol::Udp,
            },
            quantum_resistant: false,
            entry_endpoint: None,
            tunnel_interface: None,
            daita: false,
            effective_mtu: None,
            legs_bonded,
            legs_not_delivering,
            tunnel_type: talpid_types::net::TunnelType::Warren,
        }
    }

    #[test]
    fn a_bond_with_legs_that_do_not_deliver_is_a_warning_counting_those_that_do() {
        let (status, observation) = bonded_legs_observation(&endpoint(8, 3));
        assert_eq!(status, Status::Warn);
        assert!(
            observation.starts_with("8 bonded, 5 delivering"),
            "{observation}"
        );
    }

    #[test]
    fn a_bond_whose_every_leg_delivers_is_ok() {
        let (status, observation) = bonded_legs_observation(&endpoint(8, 0));
        assert_eq!(status, Status::Ok);
        assert!(
            observation.starts_with("8 bonded, all 8 delivering"),
            "{observation}"
        );
    }

    #[test]
    fn an_unmeasured_bond_claims_nothing() {
        let (status, observation) = bonded_legs_observation(&endpoint(0, 0));
        assert_eq!(status, Status::Info);
        assert!(observation.starts_with("not measured yet"), "{observation}");
    }

    #[test]
    fn ages_are_reported_in_the_largest_unit_that_fits() {
        assert_eq!(format_age(45), "45s");
        assert_eq!(format_age(3_599), "59m");
        assert_eq!(format_age(3_600), "1h");
        assert_eq!(format_age(86_400), "1d");
        assert_eq!(format_age(7 * 86_400), "7d");
    }

    use mullvad_management_interface::types::nat_pmp_status::{
        Mapping,
        mapping::{HeldBy, Holders},
    };

    fn rule(internal_port: u32, holders: Holders) -> Mapping {
        Mapping {
            internal_port,
            protocol: mullvad_management_interface::types::nat_pmp_settings::Proto::Tcp as i32,
            holders: holders as i32,
            ..Default::default()
        }
    }

    #[test]
    fn a_port_held_outside_the_tunnel_is_a_warning() {
        let held = Mapping {
            held_by: Some(HeldBy::HeldByExcludedApp("qbittorrent".to_owned())),
            ..rule(6881, Holders::Told)
        };

        let rows = forward_holder_observations(&[held, rule(51413, Holders::Told)]);

        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].0, Status::Warn);
        assert!(
            rows[0].1.starts_with("6881/TCP: held by qbittorrent, "),
            "{rows:?}"
        );
    }

    #[test]
    fn no_holder_is_claimed_where_the_host_cannot_tell() {
        assert_eq!(
            forward_holder_observations(&[rule(6881, Holders::Told)]),
            [(
                Status::Info,
                "no rule's port is held by an application outside the tunnel".to_owned()
            )]
        );
        // A rule on port 0 the daemon did not judge yet, or a host that does
        // not tell.
        assert_eq!(
            forward_holder_observations(&[rule(6881, Holders::Told), rule(0, Holders::Untold)]),
            [(
                Status::Info,
                "this system does not tell which application holds a forwarded port".to_owned()
            )]
        );
        assert_eq!(
            forward_holder_observations(&[],),
            [(Status::Info, "no port forwarding rule".to_owned())]
        );
    }

    #[test]
    fn another_account_is_told_the_holders_are_not_shown_to_it() {
        assert_eq!(
            forward_holder_observations(&[rule(0, Holders::Withheld)]),
            [(
                Status::Info,
                "who holds a forwarded port is not shown to this account".to_owned()
            )]
        );
    }
}
