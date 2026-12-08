package com.warrenbrowse.vpn.lib.model

import java.net.InetAddress

sealed class ErrorStateCause {
    class AuthFailed(val error: AuthFailedError) : ErrorStateCause() {
        fun isCausedByExpiredAccount(): Boolean {
            return error is AuthFailedError.ExpiredAccount
        }
    }

    data object Ipv6Unavailable : ErrorStateCause()

    sealed class FirewallPolicyError : ErrorStateCause() {
        data object Generic : FirewallPolicyError()
    }

    data object DnsError : ErrorStateCause()

    data class InvalidDnsServers(val addresses: List<InetAddress>) : ErrorStateCause()

    data object StartTunnelError : ErrorStateCause()

    /**
     * The tunnel reconnected too many times in a short window (the network is
     * flapping). The retry loop was stopped and the tunnel parked here so the
     * user can act once the connection settles. Under lockdown the kill switch
     * stays engaged, so traffic is blocked rather than leaked, while parked.
     */
    data object WarrenTunnelFlapping : ErrorStateCause()

    /**
     * The tunnel dropped too many times in a short window with lockdown mode
     * off, so the retry loop stopped and the traffic went back to the regular
     * network, outside the VPN. Never blocking. It has its own copy because the
     * generic non-blocking copy reports a firewall that could not block, while
     * this release is the policy with lockdown mode off, and the user needs
     * to know that lockdown mode keeps the traffic blocked instead.
     */
    data object WarrenTrafficReleased : ErrorStateCause()

    /**
     * The device is online and its network carries no address family any
     * entry the circuit may use can be dialed on (an IPv6-only mobile network
     * with an entry country whose servers publish IPv4 only, topic 210). The
     * retry loop is parked and the kill switch is holding the traffic, so this
     * is the one blocked state waiting cannot end: the user changes network,
     * picks another entry country or location, or disconnects. Distinct from
     * [IsOffline], which would be a lie here (the phone browses normally).
     */
    data object WarrenNoDialableNetwork : ErrorStateCause()

    /**
     * The kill switch (lockdown) is intentionally blocking traffic because the
     * tunnel is down. This is the protective state working as designed, NOT a
     * failure: do not map it to [FirewallPolicyError] (which means the OS
     * firewall could not be applied and tells the user to send a problem
     * report). The block succeeded; the message just informs the user.
     */
    data object WarrenKillSwitchActive : ErrorStateCause()

    data class TunnelParameterError(val error: ParameterGenerationError) : ErrorStateCause()

    data object IsOffline : ErrorStateCause()

    data object NotPrepared : ErrorStateCause()

    data class OtherAlwaysOnApp(val appName: String) : ErrorStateCause()

    data object OtherLegacyAlwaysOnApp : ErrorStateCause()

    data class NoRelaysMatchSelectedPort(val port: Port) : ErrorStateCause()

    data class InvalidIpv6Config(
        val addresses: List<String>,
        val routes: List<String>,
        val dnsServers: List<String>,
    ) : ErrorStateCause()
}

sealed interface AuthFailedError {
    data object ExpiredAccount : AuthFailedError

    data object InvalidAccount : AuthFailedError

    data object TooManyConnections : AuthFailedError

    // Warren: a tokens-only session found no session token the exit admits, for another reason
    // than the device limit; another device of the account may hold them.
    data object NoSessionToken : AuthFailedError

    // Warren: two different exits refused this device's time on the dated session setup; the
    // device clock is wrong and the app asks for automatic date and time.
    data object ClockSkew : AuthFailedError

    // Warren: the exit offers no seal at the quantum-resistant floor (its signed descriptor
    // carries no post-quantum key) and no other exit the pin allows does; the exit must be
    // updated.
    data object ExitBelowSealFloor : AuthFailedError

    // Warren: the account was explicitly revoked (banned) by the operator (its
    // pubkey is on the signed CRL). Distinct from ExpiredAccount (renewable) so
    // the app shows a suspension rather than a renew prompt. [lapsesAtUnixSecs]
    // is when it ends on its own, null when the source did not say.
    data class Banned(val lapsesAtUnixSecs: Long? = null) : AuthFailedError

    // Warren: banned specifically for port-forwarding abuse (warren-core doc
    // 105). Distinct from Banned only so the app can show a forwarded-port
    // specific suspension; both are equally fatal.
    data class BannedPortForwarding(val lapsesAtUnixSecs: Long? = null) : AuthFailedError

    data object Unknown : AuthFailedError

    companion object {
        private val TOKEN = Regex("""^\[([A-Z_]+)\]""")

        /**
         * The ban an auth-failed reason names by its leading `[TOKEN]`, the
         * form the Rust side writes it in (`warren_standing::Ban::auth_failed_reason`,
         * the desktop `mullvad-types` `AuthFailed` parser reads the same):
         * `[BANNED_PORT_FORWARDING]` or `[BANNED]`. `null` for any other
         * reason, which is not a ban.
         */
        fun banOf(reason: String, lapsesAtUnixSecs: Long?): AuthFailedError? =
            when (TOKEN.find(reason)?.groupValues?.get(1)) {
                "BANNED_PORT_FORWARDING" -> BannedPortForwarding(lapsesAtUnixSecs)
                "BANNED" -> Banned(lapsesAtUnixSecs)
                else -> null
            }

        /**
         * The account verdict an auth-failed reason names by its leading
         * `[TOKEN]`: a ban (see [banOf]), `[TOO_MANY_CONNECTIONS]` when the
         * exit refused another device past the account's limit, or
         * `[NO_SESSION_TOKEN]` when no session token was at hand, or
         * `[CLOCK_SKEW]` when two exits refused this device's time, or
         * `[EXIT_BELOW_SEAL_FLOOR]` when the exit must be updated. `null` for a
         * reason that carries none of them.
         */
        fun fromReason(reason: String, lapsesAtUnixSecs: Long?): AuthFailedError? =
            banOf(reason, lapsesAtUnixSecs)
                ?: when (TOKEN.find(reason)?.groupValues?.get(1)) {
                    "TOO_MANY_CONNECTIONS" -> TooManyConnections
                    "NO_SESSION_TOKEN" -> NoSessionToken
                    "CLOCK_SKEW" -> ClockSkew
                    "EXIT_BELOW_SEAL_FLOOR" -> ExitBelowSealFloor
                    else -> null
                }
    }
}
