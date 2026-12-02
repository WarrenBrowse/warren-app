use anyhow::{Context, Result};
use clap::{Args, Subcommand};
use futures::StreamExt;
use mullvad_management_interface::{MullvadProxyClient, client::DaemonEvent};
use mullvad_types::{device::DeviceState, states::TunnelState};
use serde::Serialize;
use std::fmt::Debug;

use crate::format;

#[derive(Subcommand, Debug, PartialEq)]
pub enum Status {
    /// Listen for tunnel state changes
    Listen,
}

#[derive(Args, Debug)]
pub struct StatusArgs {
    /// Enable verbose output
    #[arg(long, short = 'v')]
    verbose: bool,

    /// Enable debug output
    #[arg(long, short = 'd', conflicts_with_all = ["verbose", "json"])]
    debug: bool,

    /// Format output as JSON. The first object also carries
    /// `pin_fallback_active` (the chosen location is under maintenance and the
    /// connection runs through another location); `status listen` prints the
    /// later tunnel states as they are, without it.
    #[arg(long, short = 'j', conflicts_with_all = ["verbose", "debug"])]
    json: bool,
}

impl Status {
    pub async fn listen(
        mut rpc: MullvadProxyClient,
        args: StatusArgs,
        mut previous_tunnel_state: TunnelState,
    ) -> Result<()> {
        let mut event_stream = rpc.events_listen().await?;
        while let Some(event) = event_stream.next().await {
            match event? {
                DaemonEvent::TunnelState(new_state) => {
                    if !print_debug_or_json(&args, "New tunnel state", &new_state)? {
                        format::print_state(&new_state, Some(&previous_tunnel_state), args.verbose);
                        previous_tunnel_state = new_state;
                    }
                }
                DaemonEvent::Settings(settings) => {
                    print_debug_or_json(&args, "New settings", &settings)?;
                }
                DaemonEvent::RelayList(relay_list) => {
                    print_debug_or_json(&args, "New relay list", &relay_list)?;
                }
                DaemonEvent::AppVersionInfo(app_version_info) => {
                    print_debug_or_json(&args, "New app version info", &app_version_info)?;
                }
                DaemonEvent::Device(device) => {
                    print_debug_or_json(&args, "Device event", &device)?;
                }
                DaemonEvent::NewAccessMethod(access_method) => {
                    print_debug_or_json(&args, "New access method", &access_method)?;
                }
                DaemonEvent::NewAccountStrike(notice) => {
                    if !print_debug_or_json(&args, "New port forwarding warning", &notice)? {
                        println!("{}", crate::standing::notice_line(&notice));
                        println!("{}", crate::standing::CONTEST_LINE);
                    }
                }
                DaemonEvent::AppRoutes(routes) => {
                    print_debug_or_json(&args, "New app routes", &routes)?;
                }
                DaemonEvent::LeakDetected(leak) => {
                    #[derive(Debug, Serialize)]
                    struct Leak {
                        interface: String,
                        reachable: Vec<std::net::IpAddr>,
                    }
                    let leak = Leak {
                        interface: leak.interface,
                        reachable: leak.reachable_nodes,
                    };
                    print_debug_or_json(&args, "Leak detected", &leak)?;
                }
            }
        }
        Ok(())
    }
}

pub async fn handle(cmd: Option<Status>, args: StatusArgs) -> Result<()> {
    let mut rpc = MullvadProxyClient::new().await?;
    let state = rpc.get_tunnel_state().await?;
    // The device belongs to the account that owns Warren here: another
    // account still gets the tunnel state, just not the warning about it.
    if let Some(device) = unless_refused(rpc.get_device().await)? {
        print_account_logged_out(&state, &device);
    }
    // Informative only: a daemon that cannot answer it still gets its tunnel
    // state printed.
    let pin_fallback = rpc.get_warren_pin_fallback_active().await.ok();

    // Informative only, like the line above. The daemon backs this stream with
    // a `watch` channel, so its first item is the current snapshot.
    let port_forwarding = if args.debug {
        None
    } else {
        match rpc.nat_pmp_status_updates().await {
            Ok(mut stream) => stream.next().await.and_then(Result::ok),
            Err(_) => None,
        }
    };
    if args.json {
        let json = state_json(
            &state,
            pin_fallback,
            port_forwarding
                .as_ref()
                .map(|status| status.mappings.as_slice()),
        )?;
        println!("{json}");
    } else if !print_debug_or_json(&args, "New tunnel state", &state)? {
        format::print_state(&state, None, args.verbose);
    }
    if !args.json
        && let Some(line) = pin_fallback_line(pin_fallback, &state)
    {
        println!("{line}");
    }
    // The multi-hop setting the selector reads, so a script can tell it got
    // the hops it asked for. Informative only.
    if !args.json
        && let Ok(settings) = rpc.get_settings().await
    {
        println!(
            "{}",
            crate::format::multi_hop_line(&settings.warren_multi_hop)
        );
    }
    if !args.json
        && let Some(status) = &port_forwarding
    {
        for line in status
            .mappings
            .iter()
            .filter_map(super::port_forward::held_outside_line)
        {
            println!("{line}");
        }
    }

    if cmd == Some(Status::Listen) {
        Status::listen(rpc, args, state).await?;
    }
    Ok(())
}

/// `result`, with a refusal from the daemon turned into `None`: what the
/// daemon keeps for the owner of Warren on this computer.
fn unless_refused<T>(
    result: Result<T, mullvad_management_interface::Error>,
) -> Result<Option<T>, mullvad_management_interface::Error> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(mullvad_management_interface::Error::Rpc(status))
            if status.code() == mullvad_management_interface::Code::PermissionDenied =>
        {
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

fn print_account_logged_out(state: &TunnelState, device: &DeviceState) {
    match state {
        TunnelState::Connecting { .. } | TunnelState::Connected { .. } | TunnelState::Error(_) => {
            match device {
                DeviceState::LoggedOut => {
                    println!("Warning: You are not logged in to an account.")
                }
                DeviceState::Revoked => println!("Warning: This device has been revoked."),
                DeviceState::LoggedIn(_) => (),
            }
        }
        TunnelState::Disconnected { .. } | TunnelState::Disconnecting(_) => (),
    }
}

/// Said while the circuit runs outside the location the user chose: the
/// words of the desktop app's notice.
pub const PIN_FALLBACK_LINE: &str = "Server maintenance: the servers of the location you chose \
     are under maintenance. You are connected through another location until they are back.";

/// The line to add to the status, if any: only while Connected, where the
/// desktop app shows its notice, since it says where the connection runs.
/// `active` is `None` when the daemon did not tell it.
fn pin_fallback_line(active: Option<bool>, state: &TunnelState) -> Option<&'static str> {
    (state.is_connected() && active.unwrap_or(false)).then_some(PIN_FALLBACK_LINE)
}

/// The tunnel state as JSON, with `pin_fallback_active` beside it when the
/// daemon told it, and the port forwarding mappings (with who holds each
/// port) as `port-forward status --json` lists them: a script reads them all
/// from the one object it parses.
fn state_json(
    state: &TunnelState,
    pin_fallback: Option<bool>,
    port_forwarding: Option<&[mullvad_management_interface::types::nat_pmp_status::Mapping]>,
) -> Result<String> {
    if pin_fallback.is_none() && port_forwarding.is_none() {
        return serde_json::to_string(state).context("Failed to format output as JSON");
    }
    let mut json = serde_json::to_value(state).context("Failed to format output as JSON")?;
    if let Some(object) = json.as_object_mut() {
        if let Some(active) = pin_fallback {
            object.insert(
                "pin_fallback_active".to_owned(),
                serde_json::Value::Bool(active),
            );
        }
        if let Some(mappings) = port_forwarding {
            object.insert(
                "port_forwarding".to_owned(),
                super::port_forward::mappings_json(mappings)?,
            );
        }
    }
    serde_json::to_string(&json).context("Failed to format output as JSON")
}

/// Print the given value as debug or JSON output based on the provided arguments.
///
/// Returns `true` if the value was printed. Returns `false` otherwise, i.e. if
/// both `args.debug` and `args.json` are `false`.
fn print_debug_or_json<T: Debug + Serialize>(
    args: &StatusArgs,
    debug_message: &str,
    t: &T,
) -> Result<bool> {
    if args.debug {
        println!("{debug_message}: {t:#?}");
        Ok(true)
    } else if args.json {
        let json = serde_json::to_string(&t).context("Failed to format output as JSON")?;
        println!("{json}");
        Ok(true)
    } else {
        Ok(false)
    }
}

#[cfg(test)]
mod tests {
    use super::{PIN_FALLBACK_LINE, pin_fallback_line, state_json, unless_refused};
    use mullvad_management_interface::{Error, Status};
    use mullvad_types::states::TunnelState;

    fn disconnected() -> TunnelState {
        TunnelState::Disconnected {
            location: None,
            locked_down: false,
        }
    }

    fn connected() -> TunnelState {
        TunnelState::Connected {
            endpoint: talpid_types::net::TunnelEndpoint {
                endpoint: talpid_types::net::Endpoint {
                    address: "198.51.100.1:443".parse().unwrap(),
                    protocol: talpid_types::net::TransportProtocol::Udp,
                },
                quantum_resistant: false,
                entry_endpoint: None,
                tunnel_interface: None,
                daita: false,
                effective_mtu: None,
                legs_bonded: 0,
                legs_not_delivering: 0,
                tunnel_type: talpid_types::net::TunnelType::Warren,
            },
            location: None,
            feature_indicators: Default::default(),
        }
    }

    #[test]
    fn a_location_under_maintenance_is_said_in_the_plain_status() {
        assert_eq!(
            pin_fallback_line(Some(true), &connected()),
            Some(PIN_FALLBACK_LINE)
        );
        assert!(PIN_FALLBACK_LINE.contains("under maintenance"));
        assert!(PIN_FALLBACK_LINE.contains("another location"));
    }

    #[test]
    fn a_status_on_the_chosen_location_adds_nothing() {
        assert_eq!(pin_fallback_line(Some(false), &connected()), None);
        assert_eq!(
            pin_fallback_line(None, &connected()),
            None,
            "the status was refused"
        );
    }

    #[test]
    fn a_status_says_where_the_connection_runs_only_once_connected() {
        let TunnelState::Connected {
            endpoint,
            location,
            feature_indicators,
        } = connected()
        else {
            unreachable!("built connected")
        };
        let connecting = TunnelState::Connecting {
            endpoint,
            location,
            feature_indicators,
        };

        assert_eq!(pin_fallback_line(Some(true), &connecting), None);
        assert_eq!(pin_fallback_line(Some(true), &disconnected()), None);
    }

    #[test]
    fn the_json_status_carries_the_maintenance_flag_beside_the_state() {
        let json: serde_json::Value =
            serde_json::from_str(&state_json(&disconnected(), Some(true), None).unwrap()).unwrap();

        assert_eq!(json["pin_fallback_active"], serde_json::Value::Bool(true));
        assert_eq!(json["state"], "disconnected", "the state keeps its shape");
    }

    #[test]
    fn the_json_status_says_who_holds_a_forwarded_port() {
        use mullvad_management_interface::types::nat_pmp_status::{
            Mapping,
            mapping::{HeldBy, Holders},
        };
        let held = Mapping {
            internal_port: 6881,
            holders: Holders::Told as i32,
            held_by: Some(HeldBy::HeldByExcludedApp("qbittorrent".to_owned())),
            ..Default::default()
        };

        let json: serde_json::Value =
            serde_json::from_str(&state_json(&disconnected(), None, Some(&[held])).unwrap())
                .unwrap();

        assert_eq!(
            json["port_forwarding"][0]["held_by_excluded_app"],
            "qbittorrent"
        );
        assert_eq!(json["port_forwarding"][0]["holders"], "told");
    }

    #[test]
    fn a_refused_status_leaves_the_json_state_as_it_was() {
        let plain = serde_json::to_string(&disconnected()).unwrap();

        assert_eq!(state_json(&disconnected(), None, None).unwrap(), plain);
    }

    #[test]
    fn a_refusal_leaves_nothing_to_show() {
        let refused = Err::<(), _>(Error::from(Status::permission_denied(
            "Warren is set up by another account on this computer",
        )));

        assert!(matches!(unless_refused(refused), Ok(None)));
    }

    #[test]
    fn any_other_failure_is_still_an_error() {
        let down = Err::<(), _>(Error::from(Status::unavailable("daemon is down")));

        assert!(unless_refused(down).is_err());
        assert!(matches!(unless_refused(Ok(7)), Ok(Some(7))));
    }
}
