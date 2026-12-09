package com.warrenbrowse.vpn.lib.model

data class VersionInfo(
    val currentVersion: String,
    val isSupported: Boolean,
    // Newest stable version newer than [currentVersion], or null when none is
    // known. Drives the sideload-only "update available" notification.
    val availableUpgrade: String? = null,
    // The API refused this build's sign-in because the account now signs in
    // with its post-quantum key (`update_required`). When set, [isSupported] is
    // false too and the forced-update gate says this reason.
    val accountUpdateRequired: Boolean = false,
)
