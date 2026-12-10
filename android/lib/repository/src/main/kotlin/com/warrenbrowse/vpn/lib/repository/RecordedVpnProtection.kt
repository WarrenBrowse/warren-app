package com.warrenbrowse.vpn.lib.repository

import java.time.Instant

/**
 * How the OS ran this app's tunnel the last time it came up, as the service read it from
 * `VpnService`: whether this app is the always-on VPN, and whether connections without it are
 * blocked. [recordedAt] is when it was read; the user may have changed the setting since.
 */
data class RecordedVpnProtection(
    val alwaysOnVpn: Boolean,
    val lockdown: Boolean,
    val recordedAt: Instant,
)
