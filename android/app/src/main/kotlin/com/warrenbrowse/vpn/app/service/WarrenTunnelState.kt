package com.warrenbrowse.vpn.app.service

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive

// Tunnel lifecycle state owned by `WarrenQuinnAdapter`. Mirrors the int code
// returned by `WarrenJni.getTunnelStatus()`:
//   0 = Disconnected
//   1 = Connecting
//   2 = Connected
//   3 = Reconnecting
//   negative = Failed
sealed class WarrenTunnelState {
    data object Disconnected : WarrenTunnelState()

    /**
     * Dialling, carrying the config being dialled so the UI can name the exit and raise its feature
     * chips from the first frame. The fields default to empty for the callers that have no config
     * yet (the status-code bootstrap).
     */
    data class Connecting(
        val exitEndpointHost: String? = null,
        val entryEndpointHost: String? = null,
        val multiHop: Boolean = false,
        val daita: Boolean = false,
        val exitPubkeyHex: String? = null,
    ) : WarrenTunnelState()

    /**
     * Teardown in flight: the native session is being dropped and the TUN released. [reconnecting]
     * marks a teardown that is already on its way back up (a settings change or a location switch),
     * which the UI presents as a connection in progress.
     */
    data class Disconnecting(val reconnecting: Boolean = false) : WarrenTunnelState()

    /** [exitId] is the exit's key (`exit_pubkey_hex`), empty until the adapter hydrates it. */
    data class Connected(
        val exitId: String,
        val assignedNatPmpPort: Int?,
        val multiHop: Boolean,
        val daita: Boolean,
        // "host:port" literals from the active WarrenTunnelConfig, surfaced
        // to the main connection card via WarrenConnectedInfo. Default to
        // empty/null so callers that don't have the config (e.g. the
        // fromStatusCode bootstrap) still compile.
        val exitEndpointHost: String = "",
        val entryEndpointHost: String? = null,
    ) : WarrenTunnelState()

    /**
     * A transparent native redial is in flight after a session loss (`warren-jni/src/redial.rs`),
     * or a handover reconnect is staged. The TUN still captures all traffic (dead pump drops it),
     * so no kill-switch action is needed; the native engine escalates to [Disconnected] after 15 s
     * of continuous loss and the adapter's fail-closed policy takes over from there.
     */
    data class Reconnecting(
        val exitEndpointHost: String? = null,
        val entryEndpointHost: String? = null,
        val multiHop: Boolean = false,
        val daita: Boolean = false,
        val exitPubkeyHex: String? = null,
    ) : WarrenTunnelState()

    /**
     * Tunnel failed (no kill switch). [expired] is set when the exit refused the setup because the
     * account is not authorized (lapsed / revoked subscription), so the UI shows a "subscription
     * expired" message instead of a generic error and the reconnect loop stops.
     *
     * [flapping] is set when the tunnel dropped too many times in a short window with lockdown mode
     * off: the retry loop stopped and the traffic went back to the regular network, outside the
     * VPN, and the UI says so.
     *
     * A [reason] opening on a `[BANNED*]` token is a suspension, terminal like an expiry, lapsing
     * at [banLapsesAtUnixSecs] when that is known.
     */
    data class Failed(
        val reason: String,
        val expired: Boolean = false,
        val flapping: Boolean = false,
        val banLapsesAtUnixSecs: Long? = null,
    ) : WarrenTunnelState()

    /**
     * The tunnel is down but the kill switch (lockdown mode) is keeping a blocking interface in
     * place, so traffic is blocked rather than leaking to the physical network. Mirrors the desktop
     * `lockedDown` state / "BLOCKING INTERNET" notification.
     *
     * [flapping] is set when the lockdown reconnect loop gave up after too many drops in a short
     * window: the blackhole stays up but no further reconnect is scheduled, so the error reads as
     * an unstable network rather than a generic block.
     *
     * [expired] is set when the block is the result of the exit refusing the account (lapsed /
     * revoked subscription): the kill switch stays up (fail-closed) but the message reads as
     * "subscription expired" and no reconnect is scheduled (retrying cannot recover until renewal).
     *
     * [noDialableNetwork] is set while the retry is parked on a network that carries no address
     * family a relay dial can use (an IPv6-only mobile network against IPv4-only candidate
     * entries). The phone has working internet and the kill switch is holding its traffic, so this
     * is the one blocked state the user cannot wait out: it ends by moving to another network or by
     * disconnecting.
     */
    data class Blocking(
        val reason: String,
        val flapping: Boolean = false,
        val expired: Boolean = false,
        val noDialableNetwork: Boolean = false,
        val banLapsesAtUnixSecs: Long? = null,
    ) : WarrenTunnelState()

    companion object {
        fun fromStatusCode(code: Int): WarrenTunnelState =
            when (code) {
                0 -> Disconnected
                1 -> Connecting()
                2 ->
                    Connected(
                        exitId = "", // hydrated by Adapter when status flips to 2
                        assignedNatPmpPort = null,
                        multiHop = false,
                        daita = false,
                    )
                3 -> Reconnecting()
                4 -> Failed("subscription expired", expired = true)
                else -> Failed("native status code $code")
            }
    }
}

/**
 * What `getBanVerdict` says a session was blocked for: the auth-failed [reason], opening on its
 * `[BANNED*]` token, and when the ban lapses, `null` when the source did not say (an exit's refusal
 * carries no date).
 */
data class BanVerdict(val reason: String, val lapsesAtUnixSecs: Long?) {
    companion object {
        /** A ban the native side could not describe: the generic suspension. */
        val UNKNOWN = BanVerdict("[BANNED] access suspended", null)

        /** Reads the JNI answer; anything unreadable is [UNKNOWN], still a ban. */
        fun parse(json: String): BanVerdict =
            try {
                val obj = Json.parseToJsonElement(json) as? JsonObject
                val reason = (obj?.get("reason") as? JsonPrimitive)?.content
                val lapses =
                    (obj?.get("lapses_at_unix_secs") as? JsonPrimitive)?.content?.toLongOrNull()
                if (reason.isNullOrEmpty() || !reason.startsWith("[BANNED")) {
                    UNKNOWN
                } else {
                    BanVerdict(reason, lapses)
                }
            } catch (e: IllegalArgumentException) {
                UNKNOWN
            }
    }
}
