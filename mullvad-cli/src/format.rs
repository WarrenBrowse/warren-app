use std::collections::HashMap;

use itertools::Itertools;
use mullvad_types::{
    auth_failed::AuthFailed,
    features::{FeatureIndicator, FeatureIndicators},
    location::GeoIpLocation,
    states::TunnelState,
};
use talpid_types::{
    net::{Endpoint, TunnelEndpoint},
    tunnel::{ActionAfterDisconnect, ErrorState},
};

#[macro_export]
macro_rules! print_option {
    ($value:expr_2021 $(,)?) => {{ println!("{:<4}{:<24}{}", "", "", $value,) }};
    ($option:literal, $value:expr_2021 $(,)?) => {{ println!("{:<4}{:<24}{}", "", concat!($option, ":"), $value,) }};
    ($option:expr_2021, $value:expr_2021 $(,)?) => {{ println!("{:<4}{:<24}{}", "", format!("{}:", $option), $value,) }};
}

pub fn print_state(state: &TunnelState, previous_state: Option<&TunnelState>, verbose: bool) {
    use TunnelState::*;

    // When we enter the connected or disconnected state, am.i.mullvad.net will
    // be polled to get exit location. When it arrives, we will get another
    // tunnel state of the same enum type, but with the location filled in. This
    // match statement checks if the new state is an updated version of the old
    // one and if so skips the print to avoid spamming the user. Note that for
    // graphical frontends updating the drawn state with an identical one is
    // invisible, so this is only an issue for the CLI.
    match state {
        Disconnected {
            location,
            locked_down,
        } => {
            let old_location = match previous_state {
                Some(Disconnected {
                    location,
                    locked_down: was_locked_down,
                }) => {
                    if *locked_down && !was_locked_down {
                        print_option!("Internet access is blocked due to lockdown mode");
                    } else if !*locked_down && *was_locked_down {
                        print_option!("Internet access is no longer blocked due to lockdown mode");
                    }
                    location
                }
                _ => {
                    println!("Disconnected");
                    if *locked_down {
                        print_option!("Internet access is blocked due to lockdown mode");
                    }
                    &None
                }
            };
            let location_fmt = location.as_ref().map(format_location).unwrap_or_default();
            let old_location_fmt = old_location
                .as_ref()
                .map(format_location)
                .unwrap_or_default();
            if location_fmt != old_location_fmt {
                print_option!("Visible location", location_fmt);
            }
        }
        Connecting {
            endpoint,
            location,
            feature_indicators,
        } => {
            let (old_endpoint, old_location, old_feature_indicators) = match previous_state {
                Some(Connecting {
                    endpoint,
                    location,
                    feature_indicators,
                }) => {
                    if verbose {
                        println!("Connecting")
                    }
                    (Some(endpoint), location, Some(feature_indicators))
                }
                _ => {
                    println!("Connecting");
                    (None, &None, None)
                }
            };

            print_connection_info(
                endpoint,
                old_endpoint,
                location.as_ref(),
                old_location.as_ref(),
                feature_indicators,
                old_feature_indicators,
                verbose,
            );
        }
        Connected {
            endpoint,
            location,
            feature_indicators,
        } => {
            let (old_endpoint, old_location, old_feature_indicators) = match previous_state {
                Some(Connected {
                    endpoint,
                    location,
                    feature_indicators,
                }) => {
                    if verbose {
                        println!("Connected")
                    }
                    (Some(endpoint), location, Some(feature_indicators))
                }
                Some(Connecting {
                    endpoint,
                    location,
                    feature_indicators,
                }) => {
                    println!("Connected");
                    (Some(endpoint), location, Some(feature_indicators))
                }
                _ => {
                    println!("Connected");
                    (None, &None, None)
                }
            };

            print_connection_info(
                endpoint,
                old_endpoint,
                location.as_ref(),
                old_location.as_ref(),
                feature_indicators,
                old_feature_indicators,
                verbose,
            );
        }
        Disconnecting(ActionAfterDisconnect::Reconnect) => {}
        Disconnecting(_) => println!("Disconnecting"),
        Error(e) => print_error_state(e),
    }
}

fn connection_information(
    endpoint: Option<&TunnelEndpoint>,
    location: Option<&GeoIpLocation>,
    feature_indicators: Option<&FeatureIndicators>,
    verbose: bool,
) -> HashMap<&'static str, Option<String>> {
    let mut info: HashMap<&'static str, Option<String>> = HashMap::new();

    let endpoint_fmt = endpoint
        .map(|endpoint| format_relay_connection(endpoint, location, verbose, &feature_indicators));
    info.insert("Relay", endpoint_fmt);
    let tunnel_interface_fmt = endpoint
        .filter(|_| verbose)
        .and_then(|endpoint| endpoint.tunnel_interface.clone());
    info.insert("Tunnel interface", tunnel_interface_fmt);

    info.insert("Bonded legs", endpoint.and_then(format_bonded_legs));

    // A custom exit has no place the app can vouch for: no row rather than an
    // empty one.
    info.insert(
        "Visible location",
        location
            .map(format_location)
            .filter(|place| !place.is_empty()),
    );
    let features_fmt = feature_indicators
        .filter(|f| !f.is_empty())
        .map(ToString::to_string);
    info.insert("Features", features_fmt);
    info
}

fn print_connection_info(
    endpoint: &TunnelEndpoint,
    old_endpoint: Option<&TunnelEndpoint>,
    location: Option<&GeoIpLocation>,
    old_location: Option<&GeoIpLocation>,
    feature_indicators: &FeatureIndicators,
    old_feature_indicators: Option<&FeatureIndicators>,
    verbose: bool,
) {
    let current_info =
        connection_information(Some(endpoint), location, Some(feature_indicators), verbose);
    let previous_info =
        connection_information(old_endpoint, old_location, old_feature_indicators, verbose);
    for (name, value) in current_info
        .into_iter()
        // Hack that puts important items first, e.g. "Relay"
        .sorted_by_key(|(name, _)| ( name.len(), name.to_owned() ))
    {
        let previous_value = previous_info.get(name).and_then(|i| i.clone());
        match (value, previous_value) {
            (Some(value), None) => print_option!(name, value),
            (Some(value), Some(previous_value)) if (value != previous_value) => {
                print_option!(format!("{name} (new)"), value)
            }
            (Some(value), Some(_)) if verbose => print_option!(name, value),
            (None, None) if verbose => print_option!(name, "None"),
            (None, Some(_)) => print_option!(format!("{name} (new)"), "None"),
            _ => {}
        }
    }
}

/// The bonded-legs row: how many transport legs the tunnel carries and how many
/// of them deliver.
///
/// `None` when the tunnel monitor has published no sample (`legs_bonded == 0`),
/// so the row is absent rather than claiming a bundle of zero legs. Which legs
/// deliver is the tunnel monitor's reading (`legs_not_delivering`); the row
/// states that count and leaves the conclusion out.
fn format_bonded_legs(endpoint: &TunnelEndpoint) -> Option<String> {
    if endpoint.legs_bonded == 0 {
        return None;
    }
    Some(match endpoint.legs_not_delivering {
        0 => format!("{} (all delivering)", endpoint.legs_bonded),
        not_delivering => format!(
            "{} ({} delivering)",
            endpoint.legs_bonded,
            endpoint.legs_bonded.saturating_sub(not_delivering)
        ),
    })
}

pub fn format_location(location: &GeoIpLocation) -> String {
    let mut formatted_location = location.country.clone();
    if let Some(city) = &location.city {
        formatted_location.push_str(&format!(", {city}"));
    }
    if let Some(ipv4) = location.ipv4 {
        formatted_location.push_str(&format!(". IPv4: {ipv4}"));
    }
    if let Some(ipv6) = location.ipv6 {
        formatted_location.push_str(&format!(", IPv6: {ipv6}"));
    }
    formatted_location
}

fn format_relay_connection(
    endpoint: &TunnelEndpoint,
    location: Option<&GeoIpLocation>,
    verbose: bool,
    feature_indicators: &Option<&FeatureIndicators>,
) -> String {
    let first_hop = endpoint.entry_endpoint.as_ref().map(|entry| {
        let endpoint = format_endpoints(
            location.and_then(|l| l.entry_hostname.as_deref()),
            [*entry],
            verbose,
        );
        // If DAITA has automatically selected a multihop entry endpoint, we should clarify that
        match feature_indicators {
            Some(f)
                if f.active_features()
                    .contains(&FeatureIndicator::DaitaMultihop) =>
            {
                format!(" via {endpoint} (multihop enabled to support DAITA)")
            }
            Some(f)
                if f.active_features().contains(&FeatureIndicator::Multihop)
                    && f.active_features().contains(&FeatureIndicator::Daita) =>
            {
                format!(" via {endpoint} (multihop entry overriden by DAITA)")
            }
            _ => format!(" via {endpoint}"),
        }
    });

    let exit_endpoint = format_endpoints(
        location.and_then(|l| l.hostname.as_deref()),
        [endpoint.endpoint],
        verbose,
    );

    format!(
        "{exit_endpoint}{first_hop}",
        first_hop = first_hop.unwrap_or_default(),
    )
}

fn format_endpoints(
    hostname: Option<&str>,
    endpoints: impl AsRef<[Endpoint]>,
    verbose: bool,
) -> String {
    let endpoints = endpoints.as_ref();
    if endpoints.len() == 1 {
        return format_endpoint(hostname, &endpoints[0], verbose);
    }

    let mut endpoints_str = String::new();
    for (i, endpoint) in endpoints.iter().enumerate() {
        if i > 0 {
            endpoints_str.push_str(" | ");
        }
        endpoints_str.push_str(&endpoint.to_string());
    }

    match (hostname, verbose) {
        (Some(hostname), true) => format!("{hostname} ({endpoints_str})"),
        (None, _) => endpoints_str,
        (Some(hostname), false) => hostname.to_string(),
    }
}

fn format_endpoint(hostname: Option<&str>, endpoint: &Endpoint, verbose: bool) -> String {
    match (hostname, verbose) {
        (Some(hostname), true) => format!("{hostname} ({endpoint})"),
        (None, true) => endpoint.to_string(),
        (Some(hostname), false) => hostname.to_string(),
        (None, false) => endpoint.address.to_string(),
    }
}

fn print_error_state(error_state: &ErrorState) {
    if error_state.block_failure().is_some() {
        eprintln!("Warren daemon failed to setup firewall rules!");
        eprintln!("Daemon cannot block traffic from flowing, non-local traffic will leak");
    }

    match error_state.cause() {
        #[cfg(target_os = "linux")]
        cause @ talpid_types::tunnel::ErrorStateCause::SetFirewallPolicyError(_) => {
            println!("Blocked: {cause}");
            println!("Your kernel might be terribly out of date or missing nftables");
        }
        #[cfg(target_os = "macos")]
        cause @ talpid_types::tunnel::ErrorStateCause::NeedFullDiskPermissions => {
            println!("Blocked: {cause}");
            println!();
            println!(r#"Enable "Full Disk Access" for "Warren VPN" in the macOS system settings:"#);
            println!(
                r#"open "x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles""#
            );
            println!();
            println!("Restart the Warren daemon for the change to take effect:");
            println!(
                "launchctl unload -w /Library/LaunchDaemons/com.warrenbrowse.vpn.daemon.plist"
            );
            println!("launchctl load -w /Library/LaunchDaemons/com.warrenbrowse.vpn.daemon.plist");
        }
        talpid_types::tunnel::ErrorStateCause::AuthFailed(Some(auth_failed)) => {
            println!(
                "{}",
                auth_failed_line(AuthFailed::from(auth_failed.as_str()))
            );
        }
        cause => println!("Blocked: {cause}"),
    }
}

/// The line a blocked state caused by an authentication failure prints. The
/// daemon blocks with `InvalidAccount` only for a device the server revoked,
/// so that one and the two bans read as a revocation rather than as a failed
/// authentication.
fn auth_failed_line(auth_failed: AuthFailed) -> String {
    let revocation = matches!(
        auth_failed,
        AuthFailed::InvalidAccount | AuthFailed::Banned | AuthFailed::BannedPortForwarding
    );
    let message = get_auth_failed_message(auth_failed);
    if revocation {
        format!("Blocked: ACCESS REVOKED. {message}")
    } else {
        format!("Blocked: Authentication with remote server failed: {message}")
    }
}

const fn get_auth_failed_message(auth_failed: AuthFailed) -> &'static str {
    const INVALID_ACCOUNT_MSG: &str = concat!(
        "This device has been revoked. Log in again with `",
        env!("CARGO_BIN_NAME"),
        " account login`, or run `",
        env!("CARGO_BIN_NAME"),
        " disconnect` to unblock the internet."
    );
    const EXPIRED_ACCOUNT_MSG: &str = "You have no more VPN time left on this account. Please log in on our website to buy more credit.";
    const TOO_MANY_CONNECTIONS_MSG: &str = "This account has too many simultaneous connections. Disconnect another device or try connecting again shortly.";
    const BANNED_MSG: &str = "Your access has been revoked for a usage policy violation. Contact support if you believe this is a mistake.";
    const BANNED_PF_MSG: &str = "Your access has been revoked after repeated abuse reports about a forwarded port. You can contest this at https://warren.ro/signalements";
    const NO_SESSION_TOKEN_MSG: &str = "No session token is left for this device although the subscription is active: other devices of this account, or an older Warren version on one of them, hold the current ones. Disconnect a device from the device list in the app, or update the older one.";
    const CLOCK_SKEW_MSG: &str = "Two servers refused this device's clock. Set the date and time to automatic in the system settings, then connect again.";
    const EXIT_BELOW_SEAL_FLOOR_MSG: &str = "This server must be updated before you can connect to it: it does not offer quantum-resistant encryption.";
    const API_UNREACHABLE_MSG: &str = concat!(
        "Warren cannot reach its server to get the session tokens it connects with, so the \
         internet stays blocked to keep your traffic in the tunnel. It connects by itself once \
         the server answers. Run `",
        env!("CARGO_BIN_NAME"),
        " disconnect` to use the internet without the VPN meanwhile."
    );
    const UNKNOWN_MSG: &str = "Unknown error.";

    match auth_failed {
        AuthFailed::InvalidAccount => INVALID_ACCOUNT_MSG,
        AuthFailed::ExpiredAccount => EXPIRED_ACCOUNT_MSG,
        AuthFailed::TooManyConnections => TOO_MANY_CONNECTIONS_MSG,
        AuthFailed::Banned => BANNED_MSG,
        AuthFailed::BannedPortForwarding => BANNED_PF_MSG,
        AuthFailed::NoSessionToken => NO_SESSION_TOKEN_MSG,
        AuthFailed::ClockSkew => CLOCK_SKEW_MSG,
        AuthFailed::ExitBelowSealFloor => EXIT_BELOW_SEAL_FLOOR_MSG,
        AuthFailed::ApiUnreachable => API_UNREACHABLE_MSG,
        AuthFailed::Unknown => UNKNOWN_MSG,
    }
}

/// The Warren multi-hop setting in force, as one line: the one the selector
/// reads (`Settings::warren_multi_hop`).
pub fn multi_hop_line(settings: &mullvad_types::settings::WarrenMultiHopSettings) -> String {
    match (settings.enabled, settings.entry_country.trim()) {
        (false, _) => "Multi-hop: off".to_owned(),
        (true, "") => "Multi-hop: on, entry country chosen automatically".to_owned(),
        (true, country) => format!("Multi-hop: on, entry country {}", country.to_uppercase()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use talpid_types::net::{TransportProtocol, TunnelType};

    #[test]
    fn the_multi_hop_line_names_the_warren_setting_in_force() {
        let mut settings = mullvad_types::settings::WarrenMultiHopSettings::default();
        assert_eq!(multi_hop_line(&settings), "Multi-hop: off");
        settings.enabled = true;
        assert_eq!(
            multi_hop_line(&settings),
            "Multi-hop: on, entry country chosen automatically"
        );
        settings.entry_country = "de".to_owned();
        assert_eq!(multi_hop_line(&settings), "Multi-hop: on, entry country DE");
    }

    fn endpoint(legs_bonded: u8, legs_not_delivering: u8) -> TunnelEndpoint {
        TunnelEndpoint {
            endpoint: Endpoint {
                address: "198.51.100.1:443".parse().unwrap(),
                protocol: TransportProtocol::Udp,
            },
            quantum_resistant: false,
            entry_endpoint: None,
            tunnel_interface: None,
            // `talpid-types` enables the `daita` cfg unconditionally, so the
            // field always exists even where this crate does not set it.
            daita: false,
            effective_mtu: None,
            legs_bonded,
            legs_not_delivering,
            tunnel_type: TunnelType::Warren,
        }
    }

    /// A block the daemon holds for a revocation reads as one, whether it
    /// started while running or at boot, with what lifts it.
    #[test]
    fn a_block_for_a_revoked_device_reads_as_access_revoked() {
        let line = auth_failed_line(AuthFailed::InvalidAccount);

        assert!(line.starts_with("Blocked: ACCESS REVOKED. "), "{line}");
        assert!(line.contains("device has been revoked"), "{line}");
        assert!(line.contains("account login"), "{line}");
        assert!(line.contains("disconnect"), "{line}");
    }

    #[test]
    fn a_block_for_a_ban_reads_as_access_revoked() {
        for (ban, message) in [
            (
                AuthFailed::Banned,
                get_auth_failed_message(AuthFailed::Banned),
            ),
            (
                AuthFailed::BannedPortForwarding,
                get_auth_failed_message(AuthFailed::BannedPortForwarding),
            ),
        ] {
            let line = auth_failed_line(ban);

            assert_eq!(line, format!("Blocked: ACCESS REVOKED. {message}"));
        }
    }

    #[test]
    fn a_session_with_no_token_points_at_the_device_list() {
        let line = auth_failed_line(AuthFailed::NoSessionToken);

        assert!(
            line.starts_with("Blocked: Authentication with remote server failed: "),
            "{line}"
        );
        assert!(line.contains("device list"), "{line}");
    }

    #[test]
    fn a_refused_device_clock_asks_for_automatic_date_and_time() {
        let line = auth_failed_line(AuthFailed::ClockSkew);

        assert!(
            line.starts_with("Blocked: Authentication with remote server failed: "),
            "{line}"
        );
        assert!(line.contains("automatic"), "{line}");
    }

    #[test]
    fn an_exit_below_the_seal_floor_says_it_must_be_updated() {
        let line = auth_failed_line(AuthFailed::ExitBelowSealFloor);

        assert!(line.contains("must be updated"), "{line}");
        assert!(!line.contains("Unknown error"), "{line}");
    }

    #[test]
    fn an_unreachable_api_says_so_and_how_to_get_the_internet_back() {
        let line = auth_failed_line(AuthFailed::ApiUnreachable);

        assert!(line.contains("cannot reach its server"), "{line}");
        assert!(line.contains(" disconnect`"), "{line}");
        assert!(!line.contains("no more VPN time"), "{line}");
    }

    #[test]
    fn an_expired_account_is_not_read_as_a_revocation() {
        let line = auth_failed_line(AuthFailed::ExpiredAccount);

        assert!(
            line.starts_with("Blocked: Authentication with remote server failed: "),
            "{line}"
        );
    }

    /// The published terms call the 12-month ban a revocation, and the port
    /// forwarding one is contested on the reports page rather than through
    /// generic support.
    #[test]
    fn a_ban_reads_as_a_revocation() {
        assert_eq!(
            get_auth_failed_message(AuthFailed::Banned),
            "Your access has been revoked for a usage policy violation. Contact support if you believe this is a mistake."
        );
        assert_eq!(
            get_auth_failed_message(AuthFailed::BannedPortForwarding),
            "Your access has been revoked after repeated abuse reports about a forwarded port. You can contest this at https://warren.ro/signalements"
        );
    }

    fn location(country: &str, city: Option<&str>) -> GeoIpLocation {
        GeoIpLocation {
            ipv4: None,
            ipv6: None,
            country: country.to_owned(),
            city: city.map(str::to_owned),
            latitude: 0.0,
            longitude: 0.0,
            mullvad_exit_ip: true,
            hostname: Some("bench".to_owned()),
            entry_hostname: None,
            obfuscator_hostname: None,
        }
    }

    fn visible_location(location: &GeoIpLocation) -> Option<String> {
        connection_information(Some(&endpoint(0, 0)), Some(location), None, false)
            .remove("Visible location")
            .flatten()
    }

    /// A custom exit has no country or city the app can vouch for: its row is
    /// absent rather than empty.
    #[test]
    fn an_exit_with_no_place_prints_no_visible_location_row() {
        assert_eq!(visible_location(&location("", None)), None);
    }

    #[test]
    fn a_listed_exit_prints_its_place() {
        assert_eq!(
            visible_location(&location("Finland", Some("Helsinki"))).as_deref(),
            Some("Finland, Helsinki")
        );
    }

    #[test]
    fn an_unsampled_tunnel_prints_no_bonded_legs_row() {
        assert_eq!(format_bonded_legs(&endpoint(0, 0)), None);
    }

    #[test]
    fn a_bundle_whose_every_leg_delivers_reports_its_width() {
        assert_eq!(
            format_bonded_legs(&endpoint(8, 0)).as_deref(),
            Some("8 (all delivering)")
        );
    }

    #[test]
    fn the_row_counts_only_the_legs_that_deliver() {
        assert_eq!(
            format_bonded_legs(&endpoint(8, 3)).as_deref(),
            Some("8 (5 delivering)")
        );
    }
}
