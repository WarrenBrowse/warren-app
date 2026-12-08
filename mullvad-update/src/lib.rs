//! Support functions for securely installing or updating Mullvad VPN

#[cfg(feature = "client")]
mod client;

#[cfg(feature = "client")]
pub use client::*;

mod defaults;

/// The trust the build's own channel verifies update metadata with, which the
/// metadata signer checks its keys against before it signs.
pub use defaults::TRUSTED_METADATA;

pub mod version;

/// Package-manager side of in-app upgrades on Linux
pub mod linux;

/// Parser and serializer for version metadata
pub mod format;

#[cfg(feature = "client")]
pub mod hash;
