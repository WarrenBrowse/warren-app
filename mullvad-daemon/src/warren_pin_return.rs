//! When a circuit that left its location pin goes back to it.
//!
//! The directory updater widens past the user's pinned location when the
//! signed roster withdraws every exit there (a rollout drains them), so the
//! kill switch does not wall the host. Nothing else ever brings it back: the
//! roster is fetched hourly while connected, and a drain lasts minutes. On a
//! real exit (2026-12-01) the client was still off its pin 35 min after the
//! exit returned to service.
//!
//! The pacing and the hold are the shared ones of [`warren_pin_return`], the
//! same the SDK's pinned proxy runs; this module keys them on the user's
//! location settings.

pub(crate) use warren_pin_return::Pace;

/// The way back to the pin, keyed on the location the user pinned.
pub(crate) type PinReturn = warren_pin_return::PinReturn<PinKey>;

/// The location the user pinned, as the multi-hop settings carry it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PinKey {
    pub multi_hop: bool,
    pub entry_country: String,
    pub exit_country: String,
}

impl PinKey {
    pub(crate) fn of(settings: &mullvad_types::settings::WarrenMultiHopSettings) -> Self {
        Self {
            multi_hop: settings.enabled,
            entry_country: settings.entry_country.clone(),
            exit_country: settings.exit_country.clone(),
        }
    }
}
