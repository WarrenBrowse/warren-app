package com.warrenbrowse.vpn.lib.repository

import com.warrenbrowse.vpn.lib.model.AccountBan
import kotlinx.coroutines.flow.StateFlow

/**
 * Lib-side surface for the Warren Connect orchestrator. The concrete implementation lives in
 * `app/connect/WarrenConnectUseCase` and is bound to this interface in `di/AppModule`. The
 * interface lives here (in `lib/repository`, alongside [WalletRepository]) so any feature module -
 * `lib/feature/home/impl`, `lib/feature/settings/impl`, etc. - can consume the surface without
 * depending on the `app` module (forbidden dependency arrow).
 */
/**
 * Typed outcome of a Warren connect attempt, so the UI can react to a TOFU exit-key mismatch with a
 * warning dialog instead of swallowing a string.
 */
sealed interface WarrenConnectResult {
    /** Connect intent dispatched (or the wallet is busy); nothing to surface. */
    data object Dispatched : WarrenConnectResult

    data object WalletNotReady : WarrenConnectResult

    data object AuthorizationDenied : WarrenConnectResult

    /**
     * The exit advertises a public key different from the one pinned on first use (TOFU). The
     * tunnel was NOT dispatched; the user must explicitly trust the new key (operator rotation) or
     * reject it.
     *
     * NOTE: the compared key comes from the signed relay directory, not the live QUIC handshake, so
     * this is a directory-level advisory (catches operator rotations / a tampered directory), not
     * handshake-time pinning.
     */
    data class ExitKeyMismatch(
        val exitId: String,
        val pinnedPubkeyHex: String,
        val observedPubkeyHex: String,
    ) : WarrenConnectResult

    /** The connect never reached the tunnel; the screens show one generic message for it. */
    data class Failure(val reason: ConnectFailure) : WarrenConnectResult
}

/** Why a connect never reached the tunnel. */
enum class ConnectFailure {
    /** The relay catalogue holds no exit to dial. */
    NoRelayAvailable,

    /** The wallet secret could not be read from its secure store. */
    WalletRead,
}

interface WarrenQuinnConnectInvoker {
    /**
     * Authenticate, build config, stash mnemonic, dispatch the Quinn connect intent. Returns a
     * typed [WarrenConnectResult] so the caller can raise the pubkey-mismatch warning instead of
     * silently dropping the outcome.
     */
    suspend fun connect(): WarrenConnectResult
}

/**
 * Lossless, typed projection of the live Warren tunnel state, exposed to lib modules without
 * importing the app-private `WarrenTunnelState` type. It carries the structured fields the main
 * connection card needs (the real endpoint hosts, the feature flags, and a distinct [Failed] vs
 * [Blocking] kill-switch status), and never the engine's failure text for display.
 */
sealed interface WarrenConnectedInfo {
    data object Disconnected : WarrenConnectedInfo

    /**
     * A dial in flight, carrying the config being dialled. The card names the exit and raises its
     * chips from the first frame instead of guessing a relay and correcting itself the moment the
     * tunnel comes up.
     *
     * The hosts and the exit key are null until a config exists (a dispatch the engine has not
     * picked up yet).
     */
    sealed interface Dialling : WarrenConnectedInfo {
        val exitEndpointHost: String?
        val entryEndpointHost: String?
        val multiHop: Boolean
        val daita: Boolean
        val exitPubkeyHex: String?
    }

    data class Connecting(
        override val exitEndpointHost: String? = null,
        override val entryEndpointHost: String? = null,
        override val multiHop: Boolean = false,
        override val daita: Boolean = false,
        override val exitPubkeyHex: String? = null,
    ) : Dialling

    data class Reconnecting(
        override val exitEndpointHost: String? = null,
        override val entryEndpointHost: String? = null,
        override val multiHop: Boolean = false,
        override val daita: Boolean = false,
        override val exitPubkeyHex: String? = null,
    ) : Dialling

    /**
     * Teardown in flight. [reconnecting] marks a teardown that is already on its way back up (a
     * settings change or a location switch re-dialling the tunnel), which the card presents as a
     * connection in progress rather than as a disconnect.
     */
    data class Disconnecting(val reconnecting: Boolean = false) : WarrenConnectedInfo

    /**
     * Tunnel up. [exitEndpointHost] / [entryEndpointHost] are "host:port" literals from the active
     * `WarrenTunnelConfig` ([entryEndpointHost] is null for single-hop), [exitPubkeyHex] the key of
     * the exit it runs on, multi-hop or not. [postQuantum] is the seal the session dialled with:
     * true on X-Wing, false when the exit publishes no signed ML-KEM key and the session fell back
     * to X25519. [overCarrier] is set while the session reaches its first hop over the TLS-over-TCP
     * carrier instead of UDP.
     */
    data class Connected(
        val exitEndpointHost: String,
        val entryEndpointHost: String?,
        val multiHop: Boolean,
        val daita: Boolean,
        val assignedNatPmpPort: Int?,
        val exitPubkeyHex: String? = null,
        val postQuantum: Boolean = false,
        val overCarrier: Boolean = false,
    ) : WarrenConnectedInfo

    /**
     * Tunnel failed (no kill switch). Surfaced as a non-blocking error. [expired] is set when the
     * exit refused the account (lapsed / revoked subscription), so the card shows a "subscription
     * expired" error.
     *
     * [flapping] is set when the tunnel dropped too many times in a short window with lockdown mode
     * off: the retry loop stopped and traffic went back to the regular network, outside the VPN.
     *
     * A [reason] opening on a `[BANNED*]` token is a suspension, which ends on its own at
     * [banLapsesAtUnixSecs] when that is known.
     */
    data class Failed(
        val reason: String,
        val expired: Boolean = false,
        val flapping: Boolean = false,
        val banLapsesAtUnixSecs: Long? = null,
    ) : WarrenConnectedInfo

    /**
     * Tunnel down but the kill switch (lockdown) is keeping a blocking interface in place, so
     * traffic is blocked rather than leaking. Surfaced as a blocking error ("BLOCKED CONNECTION").
     *
     * [flapping] is set when the block is the result of the reconnect loop giving up after too many
     * drops in a short window (network flapping): the kill switch stays up but the loop stopped, so
     * the error reads as a flap rather than a generic firewall block.
     *
     * [expired] is set when the block is the result of the exit refusing the account (lapsed /
     * revoked subscription): the kill switch stays up but the error reads as "subscription expired"
     * rather than a flap.
     *
     * [noDialableNetwork] is set while the retry is parked on a network carrying no address family
     * a relay dial can use (an IPv6-only mobile network against IPv4-only candidate entries). The
     * phone has working internet, so the error must not read as "offline": waiting cannot end it.
     *
     * A [reason] opening on a `[BANNED*]` token is a suspension, as for [Failed].
     */
    data class Blocking(
        val reason: String,
        val flapping: Boolean = false,
        val expired: Boolean = false,
        val noDialableNetwork: Boolean = false,
        val banLapsesAtUnixSecs: Long? = null,
    ) : WarrenConnectedInfo
}

/**
 * Lib-side surface for the live Warren tunnel state. The concrete impl is
 * `app/service/WarrenQuinnStateProxy` which mirrors the service-owned
 * [com.warrenbrowse.vpn.app.service.WarrenQuinnAdapter.state] into a process-wide StateFlow.
 */
interface WarrenTunnelStateProvider {
    val connectedInfo: StateFlow<WarrenConnectedInfo>
}

/**
 * Lib-side surface for the live NAT-PMP port-forwarding status. The concrete impl is
 * `app/service/WarrenQuinnStateProxy`, fed by the adapter, which reads
 * `WarrenJni.getNatPmpStatus()` on every status wake. Consumers receive a raw JSON `String`
 * projection (parsed UI-side). `{"state":"idle"}` when port forwarding is off or no mapping is
 * active.
 */
interface WarrenNatPmpStatusProvider {
    val natPmpStatus: StateFlow<String>
}

/**
 * Lib-side surface for the "Country per app" route statuses (docs/app-routing.md section 2.6). The
 * concrete impl is `app/service/WarrenQuinnStateProxy`, fed by the adapter, which reads
 * `WarrenJni.getAppRoutesStatus()` on every status wake. Empty while no tunnel runs, which the UI
 * shows as "Waiting for the VPN".
 */
interface WarrenAppRoutesStatusProvider {
    val appRoutes: StateFlow<List<com.warrenbrowse.vpn.lib.model.AppRouteStatus>>
}

/**
 * Lib-side surface for the host-offline verdict: true while the device has no usable network path.
 * Independent of the tunnel state on purpose: the native session holds Connected through its
 * transparent redial window, so without this flag the user would see a green "Connected" with no
 * working network. The concrete impl is `app/connectivity/WarrenConnectivityMonitor`; the flow is
 * already debounced on the rising edge so consumers can render it directly without flashing on
 * routine network handovers.
 */
interface WarrenHostOfflineProvider {
    val hostOffline: StateFlow<Boolean>
}

/**
 * Lib-side surface for the automatic-recovery counter (redials or retry loops that reconnected the
 * tunnel without user action, since process start). The concrete impl is
 * `app/service/WarrenQuinnStateProxy`, fed by the adapter which sums the native redial count and
 * its own retry-loop accounting. Drives the "Reconnections" connection-details row.
 */
interface WarrenAutoRecoveryProvider {
    val autoRecoveryCount: StateFlow<Int>

    /**
     * `SystemClock.elapsedRealtime()` at the last recovery, null until one landed. Drives the
     * desktop "Last" row (age of the last reconnect).
     */
    val lastAutoRecoveryAtMs: StateFlow<Long?>
}

/**
 * Lib-side surface for the engine's "Reduced MTU" verdict: the usable inner payload in bytes once
 * the live path measured below the TUN MTU, null while it carries full-size packets. The same
 * meaning as the desktop chip fed by `connectedEndpoint.effectiveMtu`, and distinct from the
 * user-set MTU.
 */
interface WarrenPathMetricsProvider {
    val effectiveMtu: StateFlow<Int?>
}

/**
 * Lib-side surface for the location fallback: `true` while the session runs outside the pinned
 * location because the signed exit list withdrew every exit there (a maintenance drain), until it
 * goes back. The pin itself is unchanged, so the picker still reads it.
 */
interface WarrenPinFallbackProvider {
    val pinFallbackActive: StateFlow<Boolean>
}

/**
 * Lib-side surface for the engine's datapath verdict. `true` while the tunnel is up and carrying
 * nothing (the goodput prober's wedge verdict), which the UI must not render as protection.
 */
interface WarrenPathHealthProvider {
    val pathWedged: StateFlow<Boolean>
}

/**
 * Lib-side surface for the failover counter: automatic retries that landed on a different exit than
 * the one that dropped, since process start (desktop `failover_count`). The concrete impl is
 * `app/service/WarrenQuinnStateProxy`. Drives the "EXIT SWITCHED" banner, which the user dismisses
 * by acknowledging the count reached so far.
 */
interface WarrenFailoverProvider {
    val failoverCount: StateFlow<Int>
}

/**
 * Lib-side surface for the blackhole that holds the apps locked to the VPN while no tunnel runs
 * (docs/app-routing.md section 8.3). `true` only while that interface is up: a locked app whose
 * blackhole is down (another VPN app took the slot, the service died) reaches the bare network, and
 * the UI must say so rather than count it as blocked. The concrete impl is
 * `app/service/WarrenQuinnStateProxy`.
 */
interface WarrenLockGuardProvider {
    val lockGuardActive: StateFlow<Boolean>
}

/**
 * Lib-side surface for the Warren disconnect path. The concrete impl lives in
 * `app/connect/WarrenDisconnectUseCase` and is bound to this interface in `di/AppModule`. The
 * disconnect path does not need biometric authorisation (it tears down a running session); a plain
 * [android.content.Context] is sufficient because no UI dialog is raised.
 */
interface WarrenQuinnDisconnectInvoker {
    fun disconnect()
}

/**
 * Lib-side surface for the Warren reconnect path. Reuses the cached config + mnemonic from the
 * running session (no biometric re-prompt). No-op if there is no active session. Implementation in
 * `app/connect/WarrenReconnectUseCase`.
 */
interface WarrenQuinnReconnectInvoker {
    fun reconnect()
}

/**
 * Wire shape for a relay entry exposed by [WarrenRelayProvider]. Lives here so feature modules can
 * render the list without depending on the app module. The schema mirrors the JSON shape returned
 * by `WarrenJni.listRelays`.
 */
data class WarrenRelaySummary(
    val exitId: String,
    val exitPubkeyHex: String,
    val endpoint: String,
    val country: String,
    val city: String,
    val active: Boolean,
    val weight: Long,
    /** The fleet name (`fi-hel-bveh1`), null for a node that has not reported every component. */
    val name: String? = null,
    /**
     * The list's mark that the API stopped hearing the exit. Not a verdict: the dial judges it with
     * [readAtUnix] at its own time, so a mark the list can no longer be believed on withdraws
     * nothing.
     */
    val stale: Boolean = false,
    /** When the list this row came from was read from the API, unix seconds. */
    val readAtUnix: Long? = null,
    /**
     * The signed expiry of that list, unix seconds: past it, the list withdraws nothing it lists.
     */
    val expiresAtUnix: Long? = null,
    /** The keys (hex) of the exits that list names as evicted: never dialled. */
    val evicted: List<String> = emptyList(),
)

/**
 * Lib-side surface for the Warren relay catalogue. The concrete impl lives in
 * `app/connect/RelayCatalog` and is bound to this interface in `di/AppModule`. The location picker
 * UI in `lib/feature/settings/impl` consumes this surface to render the available relays.
 */
interface WarrenRelayProvider {
    /**
     * The cached catalogue as a stream. Consumers that derive state from the relay list observe
     * this so they recompute when a [refresh] lands, instead of latching the empty snapshot they
     * saw on a cold cache.
     */
    val catalogue: StateFlow<List<WarrenRelaySummary>>

    /**
     * Cached snapshot of the available relays. Never performs I/O, so it is safe to read during
     * composition. An empty list means the catalogue has not been fetched yet, so pair it with
     * [refresh].
     */
    fun list(): List<WarrenRelaySummary>

    /**
     * Fetch the catalogue and publish it to the snapshot [list] reads, whatever its age (the user's
     * explicit retry). The underlying call is a blocking signed round trip, so implementations move
     * off the main thread before issuing it.
     */
    suspend fun refresh(): List<WarrenRelaySummary>

    /**
     * The snapshot while it is younger than the daemon's staleness bound (one hour, the cadence of
     * the desktop relay-list updater), otherwise [refresh]. What a screen calls on entry.
     */
    suspend fun refreshIfStale(): List<WarrenRelaySummary>
}

/**
 * Outcome of a subscription-status fetch. Returned to the feature-module UI so it can render expiry
 * without depending on the app-private use case.
 */
sealed interface WarrenSubscriptionOutcome {
    /** Server returned an expiry. [expiresAtUnixSecs] is Unix epoch seconds. */
    data class Success(val expiresAtUnixSecs: Long) : WarrenSubscriptionOutcome

    /** Wallet not unlocked or the user cancelled the biometric prompt. */
    data object AuthorizationDenied : WarrenSubscriptionOutcome

    /** Wallet has no mnemonic yet (onboarding hasn't run). */
    data object WalletNotReady : WarrenSubscriptionOutcome

    /** The fetch did not complete; see [AccountRequestFailure]. */
    data class Failure(val reason: AccountRequestFailure) : WarrenSubscriptionOutcome
}

/**
 * The expiry cached when the API answered 404: the wallet has no subscription row at all. It is a
 * past instant, so every reader treats the account as out of time (desktop
 * `NEVER_ACTIVATED_EXPIRY`, the iOS 404 epoch), and it is not 0, which stays "never fetched": a
 * cache that has no answer yet must not lock out a user who started offline.
 */
const val NEVER_ACTIVATED_EXPIRY_UNIX_SECS = 1L

/**
 * Why a signed account request (a subscription fetch, a voucher redemption) did not complete.
 * Carries no server or exception text, so an outcome is safe to log and compare as it is.
 */
enum class AccountRequestFailure {
    /** The wallet secret could not be read from its secure store. */
    WalletRead,

    /** The native call threw. */
    Engine,

    /** The native call answered something that is not its envelope. */
    MalformedResponse,

    /** The server answered with an error. */
    Refused,
}

/**
 * Lib-side surface for fetching the wallet's subscription status. The concrete impl lives in
 * `app/connect/WarrenSubscriptionUseCase` and is bound to this interface in `di/AppModule`.
 * Activity-coupled because it raises a biometric prompt to unlock the mnemonic that signs the
 * request.
 */
/**
 * Outcome of redeeming a voucher. [Success.expiresAtUnixSecs] is the new subscription expiry
 * returned by the server.
 */
sealed interface WarrenVoucherOutcome {
    data class Success(val expiresAtUnixSecs: Long) : WarrenVoucherOutcome

    data object AuthorizationDenied : WarrenVoucherOutcome

    data object WalletNotReady : WarrenVoucherOutcome

    /**
     * The wallet is banned. The server refused before consuming anything: the voucher is still
     * worth its time once the ban ends, and a purchase stays claimable.
     */
    data class Banned(val ban: AccountBan) : WarrenVoucherOutcome

    /** The voucher is unknown, spent, cancelled or expired: it is worth nothing any more. */
    data object Rejected : WarrenVoucherOutcome

    data class Failure(val reason: AccountRequestFailure) : WarrenVoucherOutcome
}

interface WarrenSubscriptionInvoker {
    suspend fun fetch(): WarrenSubscriptionOutcome

    /** Redeem a Crockford-32 voucher and bind it to the wallet. */
    suspend fun redeemVoucher(voucher: String): WarrenVoucherOutcome

    /**
     * Auto-credit an app-initiated purchase: unlock once, then poll the signed redeem of the
     * purchase [claim] (its wpid and pull secret) until the payment is credited or [deadlineMs]
     * elapses. Fire-and-forget: it runs in an app-scoped coroutine that survives the browser
     * round-trip and screen navigation, and on success writes the credited expiry to
     * [WarrenLocalSettingsRepository.cachedSubscriptionExpiry] so the whole app refreshes
     * reactively.
     */
    fun startPurchasePoll(
        claim: PurchaseClaim,
        intervalMs: Long = 5_000,
        deadlineMs: Long = 10 * 60 * 1000,
    )
}
