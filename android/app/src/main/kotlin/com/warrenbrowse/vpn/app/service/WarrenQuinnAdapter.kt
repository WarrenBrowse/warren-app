package com.warrenbrowse.vpn.app.service

import android.net.ConnectivityManager
import android.net.Network
import android.net.VpnService
import android.os.ParcelFileDescriptor
import android.os.SystemClock
import co.touchlab.kermit.Logger
import com.warrenbrowse.talpid.model.Connectivity
import com.warrenbrowse.vpn.app.connectivity.RelayFamilies
import com.warrenbrowse.vpn.app.connectivity.canDialRelay
import com.warrenbrowse.vpn.app.connectivity.isOnlineWithNoDialableFamily
import com.warrenbrowse.vpn.lib.model.AppExit
import com.warrenbrowse.vpn.lib.model.AppRouting
import com.warrenbrowse.vpn.lib.model.effectiveAppExits
import com.warrenbrowse.vpn.lib.model.lockGuardRouting
import com.warrenbrowse.vpn.lib.model.resolveAppRouting
import com.warrenbrowse.vpn.lib.model.wallet.Mnemonic
import com.warrenbrowse.vpn.lib.repository.WarrenLocalSettingsRepository
import java.io.IOException
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.Flow
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.drop
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull

// Owns the Warren Quinn tunnel lifecycle for a given `WarrenVpnService`
// instance. Sits between the Android `VpnService` API and the Rust JNI:
//
//   WarrenVpnService -- onStartCommand --> WarrenQuinnAdapter.connect(config)
//                                                |
//                                                v
//                                       VpnService.Builder.establish()
//                                                |
//                                                v
//                              WarrenTunnelPlatform.connectTunnel(fd, configJson)
//                                                |
//                                                v
//                                  warren_tunnel Quinn pump
//
// State machine + reconnect-on-network-change live here, not in Rust.
//
// Every transition runs on [dispatcher], never on the caller's thread: the
// service reaches the adapter from its lifecycle scope, which is the main
// thread, and `establish()` (a Binder round trip into system_server), the
// native `connectTunnel` (config parse, PBKDF2 key derivation, TUN
// registration) and the teardown all take tens of milliseconds at the exact
// moment the connect animation starts. `WarrenQuinnAdapterTest` pins the
// thread affinity.
class WarrenQuinnAdapter(
    vpnService: VpnService,
    connectivityManager: ConnectivityManager,
    private val settings: WarrenLocalSettingsRepository,
    private val connectivity: StateFlow<Connectivity>,
    // Every VpnService / native call goes through here so the handover
    // sequence's ORDER is observable off-device; see [WarrenTunnelPlatform].
    private val platform: WarrenTunnelPlatform =
        AndroidTunnelPlatform(vpnService, connectivityManager),
    // Where the platform and native calls run; injectable so a test can name
    // the thread it expects them on.
    private val dispatcher: CoroutineDispatcher = Dispatchers.IO,
    // The config an automatic retry dials instead of the one that dropped, or
    // null to redial the same exit: desktop `assemble_failover_for_attempt`,
    // resolved by the caller from the current pin and catalogue.
    private val failoverConfig: (WarrenTunnelConfig) -> WarrenTunnelConfig? = { null },
    // Whether [failoverConfig] would dial another exit, asked on every dial
    // with no side effect (see [withDrainFailover]).
    private val hasFailoverExit: (WarrenTunnelConfig) -> Boolean = { false },
    // Injectable so a test does not sit through the production grace.
    private val dropRetryGraceMs: Long = DROP_RETRY_GRACE_MS,
    // The monotonic clock the flap guard and the recovery stamp read. A test
    // hands its own: a static mock of SystemClock is global, so an adapter
    // still running from an earlier test read the unmocked stub and failed
    // whichever test was running then.
    private val elapsedRealtimeMs: () -> Long = SystemClock::elapsedRealtime,
    // When the list is read again while no tunnel carries traffic (see
    // [ListReads]); null takes no read, which keeps a JVM test off the native
    // schedule.
    listReadSchedule: ListReadSchedule? = null,
    // Reads the list on a socket that leaves on the physical network and
    // publishes it: true when the API answered.
    private val readListOutsideTunnel: suspend () -> Boolean = { false },
    // Whether the catalogue held now withdraws the exit of a config.
    private val exitWithdrawn: (WarrenTunnelConfig) -> Boolean = { false },
    // The way back to a location pin a withdrawal moved the session off (see
    // [PinFallback]); null keeps it off, as above.
    pinReturnRule: PinReturnRule? = null,
    // The pin key a config runs outside of, null on the pin.
    private val offPinKey: (WarrenTunnelConfig) -> String? = { null },
    // Reads the list through the tunnel and publishes it.
    readListInTunnel: suspend () -> Boolean = { false },
    // Whether the list held now lets a dial pick an exit in the pin.
    pinServable: () -> Boolean = { false },
    // A fresh config on the pin, for the return.
    private val pinnedConfig: () -> WarrenTunnelConfig? = { null },
) {
    private val scope = CoroutineScope(SupervisorJob() + dispatcher)
    private val lock = Mutex()

    private val listReads: ListReads? = listReadSchedule?.let { schedule ->
        ListReads(
            scope = scope,
            read = readListOutsideTunnel,
            onRead = ::onListRead,
            schedule = schedule,
            nowMs = elapsedRealtimeMs,
        )
    }

    private val pinFallback: PinFallback? = pinReturnRule?.let { rule ->
        PinFallback(
            scope = scope,
            rule = rule,
            readList = readListInTunnel,
            pinServable = pinServable,
            // Behind the blackhole, as a failover: a reconnect of a few
            // seconds, blocked, with nothing leaving outside a tunnel.
            returnToPin = {
                val pinned = pinnedConfig()
                if (pinned != null) moveBehindBlackhole(failover = false) { pinned }
                pinned != null
            },
        )
    }

    /** True while the session runs outside the pinned location the signed list withdrew. */
    val pinFallbackActive: StateFlow<Boolean> = pinFallback?.active ?: MutableStateFlow(false)

    // The engine's refusal count last seen: a rise is a refused dial.
    private var refusalsSeen = platform.dialRefusals()

    private val _state = MutableStateFlow<WarrenTunnelState>(WarrenTunnelState.Disconnected)
    val state: StateFlow<WarrenTunnelState> = _state.asStateFlow()

    // Live NAT-PMP port-forwarding status (raw JSON from the Rust side), read
    // on every status wake. `idle` when no mapping is active.
    private val _natPmpStatus = MutableStateFlow(NATPMP_IDLE)
    val natPmpStatus: StateFlow<String> = _natPmpStatus.asStateFlow()

    // "Country per app": the route statuses (raw JSON from the Rust side,
    // parsed UI-side), read on every status wake. No route while no tunnel
    // runs, which the screen shows as waiting for the VPN.
    private val _appRoutesStatus = MutableStateFlow(APP_ROUTES_NONE)
    val appRoutesStatus: StateFlow<String> = _appRoutesStatus.asStateFlow()

    // Total automatic recoveries since process start: the Rust redial
    // engine's in-session redials (autoRecoveryCount) plus the
    // adapter's own retry-loop successes (AutoRecoveryTracker). Mirrors the
    // desktop reconnect_count row; user actions never count.
    private val autoRecovery = AutoRecoveryTracker()
    private val _autoRecoveryCount = MutableStateFlow(0)
    val autoRecoveryCount: StateFlow<Int> = _autoRecoveryCount.asStateFlow()

    // True while the engine's goodput prober reports a wedged datapath: the
    // session is up and nothing crosses it. The dead-path watches are blind to
    // this class, so without it the UI keeps claiming protection on a tunnel
    // that carries nothing.
    private val _pathWedged = MutableStateFlow(false)
    val pathWedged: StateFlow<Boolean> = _pathWedged.asStateFlow()

    // The engine's "Reduced MTU" verdict: the usable inner payload once the
    // live path measured below the TUN MTU, null while it carries full-size
    // packets. Desktop shows the same post-connect sample as its "Reduced MTU"
    // chip; the user-set MTU is a different chip on both clients.
    private val _effectiveMtu = MutableStateFlow<Int?>(null)
    val effectiveMtu: StateFlow<Int?> = _effectiveMtu.asStateFlow()

    // Whether the session dials with the post-quantum seal (X-Wing) rather
    // than the X25519 fallback, for the quantum-resistance chip.
    private val _postQuantumSealed = MutableStateFlow(false)
    val postQuantumSealed: StateFlow<Boolean> = _postQuantumSealed.asStateFlow()

    // Whether the session reaches its first hop over the TLS-over-TCP carrier
    // rather than UDP, so the connection details name TCP for that hop.
    private val _overCarrier = MutableStateFlow(false)
    val overCarrier: StateFlow<Boolean> = _overCarrier.asStateFlow()

    // When the last automatic recovery landed (`SystemClock.elapsedRealtime`),
    // null until one did. The desktop "Last" row next to "Reconnects".
    private val _lastAutoRecoveryAtMs = MutableStateFlow<Long?>(null)
    val lastAutoRecoveryAtMs: StateFlow<Long?> = _lastAutoRecoveryAtMs.asStateFlow()

    // Automatic retries that landed on a different exit than the one that
    // dropped, since process start (desktop `failover_count`). Counted when the
    // alternative connects, not when it is picked: the banner it drives
    // promises a working alternative.
    private val _failoverCount = MutableStateFlow(0)
    val failoverCount: StateFlow<Int> = _failoverCount.asStateFlow()

    // Set when the retry in flight dials another exit; consumed by the status
    // watch on the Connected edge, cleared by any user action.
    @Volatile private var pendingFailover = false

    private var activeConfig: WarrenTunnelConfig? = null
    // The address families the fleet's entry hops publish, read off the
    // directory this session dials with. Held rather than recomputed because
    // the retry loop consults it on every park, and it only changes when a new
    // directory is dialed with. Defaults to the shape every fleet had until
    // 2026 (IPv4 only), so a cold start gates exactly as it did.
    @Volatile private var relayFamilies: RelayFamilies = RelayFamilies.V4_ONLY

    /**
     * The connectivity the last dial left from. A verdict about the network (no entry routable) is
     * about this one, not about whatever the phone moved to while the verdict was on its way.
     */
    private var dialedOn: Connectivity? = null
    // Held as a zeroizable [Mnemonic] (CharArray-backed), NOT a String: the
    // recovery phrase must not linger as a long-lived immutable String on the
    // JVM heap for the whole session (a heap dump would extract it verbatim).
    // The adapter owns this instance and wipes it via close() on teardown.
    // Do NOT switch this back to a String, it would defeat zeroization.
    private var activeMnemonic: Mnemonic? = null
    private var activeFd: ParcelFileDescriptor? = null

    // The plan [activeFd]'s interface was established with, and the UIDs its
    // listed apps had then: the next session dials on that interface when its
    // own plan and those UIDs are the same.
    private var activePlan: WarrenTunInterfacePlan? = null
    private var activeUids: Map<String, Int?> = emptyMap()
    private var statusWatchJob: Job? = null
    private var networkCallback: ConnectivityManager.NetworkCallback? = null
    // The network believed to carry the datapath, `null` once it is lost and
    // before its replacement shows up. A change of THIS is what the migration
    // watchdog is told about, which is what makes the detection independent of
    // the order the system reports the two halves of a handover in.
    private var datapathNetwork: Network? = null
    // Whether the session has already adopted its baseline network. Without it,
    // a replacement arriving after the carrying network was lost would read as
    // a fresh baseline (`datapathNetwork` being null again) and no migration
    // would ever be asked for.
    private var datapathNetworkSeen = false
    private var pendingHandover: Job? = null
    // Set when a handover was handed to the native migration watchdog, cleared
    // once the session comes back or the fallback consumes it. It is what tells
    // a `Disconnected` apart: after a notification that status is the
    // watchdog's escalation (it could neither migrate nor redial the path), and
    // the answer is a fresh dial on the new network, not the generic drop
    // policy. A session death from another cause inside this window takes the
    // same fallback, which is strictly fail-closed (blackhole up, then redial).
    @Volatile private var handoverNotified = false

    // Set when an exit left the session and was failed over at once, cleared
    // once a connection lands. A second exit leaving before that is handled
    // as an ordinary drop, so a fleet refusing everywhere reaches the flap
    // guard instead of a failover loop.
    @Volatile private var exitLeftSinceConnected = false

    // Set when an exit below the seal floor was failed over, cleared once a
    // connection lands. A second refusal before that ends the session on its
    // named reason rather than cycling between exits the list held on the
    // device does not know to be below the floor.
    @Volatile private var floorRefusedSinceConnected = false

    // Kill-switch (lockdown) state. When the tunnel drops while lockdown is
    // enabled we keep `blockingFd` established as a blackhole interface so
    // traffic stays captured instead of leaking to the physical network.
    private var blockingFd: ParcelFileDescriptor? = null

    // The plan the blackhole up was established with, and the UIDs its listed
    // apps had then: a package event re-establishes it only when they changed,
    // since every establish over an interface of the app is a swap.
    private var blockingPlan: WarrenTunInterfacePlan? = null
    private var blockingUids: Map<String, Int?> = emptyMap()
    // The blackhole that holds the apps locked to the VPN while neither the
    // tunnel nor the kill switch does (docs/app-routing.md section 8).
    private var lockGuardFd: ParcelFileDescriptor? = null
    private val _lockGuardActive = MutableStateFlow(false)

    /**
     * Whether locked apps are held by their own blackhole, which the service keeps in the
     * foreground.
     */
    val lockGuardActive: StateFlow<Boolean> = _lockGuardActive.asStateFlow()

    // Distinguishes a user-requested teardown (release traffic) from an
    // unexpected drop (engage the kill switch).
    private var userInitiatedDisconnect = false

    // How many times the user disconnected. A dial queued behind a wait (the
    // reconnect's close wait) reads it under [lock] before it runs: one that
    // moved means the user disconnected meanwhile, and the dial is dropped.
    // Read off the lock when an automatic move is scheduled, hence volatile.
    @Volatile private var userStops = 0L

    // Detects a flapping tunnel so the lockdown reconnect loop stops hammering
    // a network that is clearly down. Reset on a real connect + user teardown.
    private val flapDetector = FlapDetector()

    init {
        // "Country per app": the countries in force reach the engine at once,
        // and a running tunnel follows them without a reconnect of its main
        // session (docs/app-routing.md section 2.2). The include-only list a
        // country joins still re-establishes the TUN below, as any list does.
        scope.launch {
            combine(
                    settings.splitMode,
                    settings.excludedApps,
                    settings.appExits,
                    settings.appExitsEnabled,
                    settings.lockedApps,
                ) { _, _, _, _, _ ->
                    currentAppExits()
                }
                .distinctUntilChanged()
                .collect { exits -> platform.setAppRoutes(appExitsWireJson(exits)) }
        }
        // Re-establish the TUN when the split-tunnelling selection changes while
        // connected, so newly excluded/included apps take effect without a
        // manual reconnect. The current-value emission is skipped (drop(1)); a
        // reconnect only fires from a settled Connected state. A blackhole up
        // at that moment is replaced instead: an app just added to an
        // include-only list is not held by the one already up.
        scope.launch {
            combine(
                    listOf<Flow<Any?>>(
                        settings.splitMode,
                        settings.excludedApps,
                        settings.includedApps,
                        settings.appExits,
                        settings.appExitsEnabled,
                        settings.lockedApps,
                    ),
                ) {
                    currentAppRouting()
                }
                .drop(1)
                .distinctUntilChanged()
                .collect {
                    if (activeConfig != null && _state.value is WarrenTunnelState.Connected) {
                        Logger.i("split-tunnelling selection changed; re-establishing tunnel")
                        reconnect()
                    } else {
                        refreshBlackhole()
                    }
                }
        }
        // The guard follows the locked apps while it holds them, or while it
        // should: a first lock set with no tunnel brings it up at once.
        scope.launch {
            settings.lockedApps.drop(1).distinctUntilChanged().collect { refreshLockGuard() }
        }
    }

    /**
     * The apps the TUN captures, from the split settings, the countries in force (an app with one
     * is tunneled in include-only), the locked apps (never outside the tunnel) and the installed
     * apps.
     */
    private fun currentAppRouting(): AppRouting =
        tunAppRouting(
            resolveAppRouting(
                settings.splitMode.value,
                settings.excludedApps.value,
                settings.includedApps.value,
                currentAppExits().keys,
                settings.lockedApps.value,
                platform::isAppInstalled,
            ),
            platform.selfPackage,
        )

    /** The countries in force, by package name (docs/app-routing.md section 1). */
    private fun currentAppExits(): Map<String, AppExit> =
        effectiveAppExits(
            settings.splitMode.value,
            settings.excludedApps.value,
            settings.appExits.value,
            settings.appExitsEnabled.value,
            settings.lockedApps.value,
        )

    /**
     * Whether a drop keeps traffic blocked whatever the flap guard says. Include-only does: its
     * blackhole holds only the included apps, so releasing strands nobody and would let an included
     * app out in clear.
     */
    private fun failsClosed(config: WarrenTunnelConfig): Boolean =
        config.lockdownMode || currentAppRouting() is AppRouting.OnlyFor

    /**
     * Whether the interface [activeFd] holds blocks what a blackhole would, read from the plan it
     * was established with: every app, and every IPv4 and IPv6 address, the local network included.
     * Then it is the kill switch as it stands.
     */
    private fun holdsLikeBlackhole(): Boolean {
        val plan = activePlan ?: return false
        return activeFd != null &&
            plan.appRouting == AppRouting.AllApps &&
            plan.routes.any {
                it.address == WarrenTunDefaults.IPV4_DEFAULT_ROUTE && it.prefixLength == 0
            } &&
            plan.routes.any {
                it.address == WarrenTunDefaults.IPV6_DEFAULT_ROUTE && it.prefixLength == 0
            }
    }

    private fun blackholePlan(config: WarrenTunnelConfig): WarrenTunInterfacePlan =
        planTunInterface(config, blocking = true, appRouting = currentAppRouting())

    /**
     * Hold the locked apps behind their own blackhole while neither the tunnel nor the kill switch
     * does: from a service started with no tunnel (a boot, a lock set while disconnected). A no-op
     * while either runs.
     */
    suspend fun holdLockedApps() = withContext(dispatcher) { refreshLockGuard() }

    private suspend fun refreshLockGuard() = lock.withLock {
        if (activeFd != null || blockingFd != null) return@withLock
        holdLockedAppsLocked()
    }

    /**
     * Put up, replace (new one first) or take down the guard for the locked apps on the device.
     * Must be called holding [lock]. A guard that cannot be established (the VPN permission was
     * withdrawn) leaves the previous one.
     */
    private fun holdLockedAppsLocked() {
        val routing = lockGuardRouting(settings.lockedApps.value, platform::isAppInstalled)
        if (routing !is AppRouting.OnlyFor) {
            releaseLockGuard()
            return
        }
        val fd = platform.establish(planLockGuard(routing))
        if (fd == null) {
            Logger.w("WarrenQuinnAdapter: the locked apps could not be held")
            return
        }
        lockGuardFd?.close()
        lockGuardFd = fd
        _lockGuardActive.value = true
    }

    private fun releaseLockGuard() {
        lockGuardFd?.close()
        lockGuardFd = null
        _lockGuardActive.value = false
    }

    /**
     * Replace a blackhole that is up with one for the current selection, new one first, only when
     * the selection or its apps' UIDs changed: each establish is a swap, a few milliseconds in
     * which Android has moved the per-app rules, so an update of any app while blocked must not
     * open the kill switch for an instant.
     */
    private suspend fun refreshBlackhole() = lock.withLock {
        val config = activeConfig ?: return@withLock
        val stale = blockingFd ?: return@withLock
        val plan = blackholePlan(config)
        val uids = uidsOf(plan)
        if (plan == blockingPlan && uids == blockingUids) return@withLock
        val fd = platform.establish(plan) ?: return@withLock
        blockingFd = fd
        blockingPlan = plan
        blockingUids = uids
        stale.close()
        Logger.i("split-tunnelling selection changed; blackhole re-established")
    }

    /**
     * Establish a Quinn session. Ownership of [mnemonic] transfers to the adapter, which holds it
     * (zeroizable) for the session so the reconnect / handover paths can re-derive the SigningKey
     * without re-prompting BiometricPrompt, and wipes it via close() on teardown. Internal
     * reconnect paths pass the already-owned mnemonic back in (same instance), which is reused
     * rather than re-stored.
     */
    suspend fun connect(config: WarrenTunnelConfig, mnemonic: Mnemonic) =
        withContext(dispatcher) { connectLocked(config, mnemonic) }

    /**
     * [queuedAfterStops] is the [userStops] count a dial queued behind a wait was asked under: when
     * the user disconnected since, the dial is dropped before anything is established or blocked on
     * its behalf, so the user ends disconnected with the network free.
     */
    private suspend fun connectLocked(
        config: WarrenTunnelConfig,
        mnemonic: Mnemonic,
        queuedAfterStops: Long? = null,
    ) = lock.withLock {
        if (queuedAfterStops != null && queuedAfterStops != userStops) {
            Logger.i("WarrenQuinnAdapter: the user disconnected during the reconnect; not dialling")
            return@withLock
        }
        if (_state.value !is WarrenTunnelState.Disconnected) {
            Logger.w("WarrenQuinnAdapter: connect() called while not disconnected")
            // Never zero the session's own mnemonic; only wipe a foreign one
            // that we are refusing to take ownership of.
            if (mnemonic !== activeMnemonic) mnemonic.close()
            return@withLock
        }
        _state.value = connectingFrom(config)
        userInitiatedDisconnect = false
        handoverNotified = false
        activeConfig = config
        relayFamilies = platform.relayFamilies(config)
        dialedOn = connectivity.value
        if (mnemonic !== activeMnemonic) {
            activeMnemonic?.close()
            activeMnemonic = mnemonic
        }

        // Ensure the native side holds no stale tunnel before establishing a
        // new one. On a session drop/block the Quinn task dies but the native
        // ACTIVE_TUNNEL slot is cleared only by disconnectTunnel(), so a
        // reconnect would otherwise hit "Tunnel already running". Idempotent:
        // a no-op on the first connect (slot empty).
        platform.disconnectTunnel()

        val plan = planTunInterface(config, appRouting = currentAppRouting())
        // Read once per dial, under the lock: what the interface routes.
        val uids = uidsOf(plan)
        val held =
            interfaceFor(plan, uids)
                ?: run {
                    onSessionDown(config, "VpnService.Builder.establish() returned null")
                    return@withLock
                }
        val fd = held.fd
        // Whether [fd] is a second handle on the held interface, as
        // [interfaceFor] returned it: a held one that could not be dup'ed was
        // replaced by a new one, which is no reuse.
        val reused = held.reused
        // Retain a dup of the TUN fd so the VPN interface stays established even
        // after the native side closes its copy on an unexpected session death:
        // traffic keeps entering the now-unread TUN (blocked, not leaked) until
        // the status watch installs the real blackhole. Without this the
        // interface tears down the instant Rust drops the fd, leaking clear
        // traffic on the physical link until the drop is observed. The
        // fail-closed logic below relies on activeFd being a LIVE handle to the
        // interface.
        val liveDup =
            try {
                fd.dup()
            } catch (e: IOException) {
                Logger.e(throwable = e) { "failed to dup TUN fd; aborting connect" }
                if (reused) {
                    // A second handle on the interface still held: the held one stays.
                    fd.close()
                } else {
                    // The only handle of the interface that just replaced the held
                    // one: it becomes the hold, and the replaced one's handle goes.
                    activeFd?.close()
                    activeFd = fd
                    activePlan = plan
                    activeUids = uids
                }
                onSessionDown(config, "TUN fd dup failed")
                return@withLock
            }
        // A handle still here is the held interface: either the one this dial
        // reuses (the new handle keeps it), or one a new interface just replaced.
        activeFd?.close()
        activeFd = liveDup
        if (!reused) activeUids = uids
        activePlan = plan
        // The live interface holds the locked apps from here (they are never
        // outside the tunnel), so their own blackhole can go.
        releaseLockGuard()

        val wire =
            withDrainFailover(config).copy(appExits = appExitsWire(currentAppExits())).toWireJson()
        val rc =
            try {
                mnemonic.useAsString { phrase ->
                    platform.connectTunnel(fd.detachFd(), phrase, wire)
                }
            } catch (e: IllegalStateException) {
                // The cached mnemonic was wiped between scheduling and this
                // (re)connect, e.g. a user disconnect raced an automatic retry.
                // Fail closed instead of crashing the VPN service.
                Logger.w(throwable = e) { "connect: mnemonic unavailable, aborting" }
                // Never handed to the native side: the adapter's own handle holds
                // the interface, this one goes now rather than at collection.
                fd.close()
                onSessionDown(config, "mnemonic unavailable")
                return@withLock
            } catch (e: RuntimeException) {
                // Any other native-thrown error (e.g. a residual "Tunnel already
                // running" from a state desync). Fail closed into onSessionDown
                // rather than let an uncaught exception crash the VpnService.
                Logger.w(throwable = e) { "connect: native connectTunnel threw, aborting" }
                onSessionDown(config, e.message ?: "connectTunnel threw")
                return@withLock
            }
        if (rc != 0) {
            onSessionDown(config, "connectTunnel returned $rc")
            return@withLock
        }

        // The real tunnel is being (re)established: drop any blackhole
        // interface left over from a previous lockdown drop.
        exitBlockingMode()

        // Follow the Rust-side session status and translate transitions back
        // to `WarrenTunnelState`. The native side wakes this loop on every
        // change it publishes (a status edge, a datapath verdict, a NAT-PMP
        // transition, a landed redial), so a transition reaches the UI the
        // moment it happens and an idle session costs no wakeups; the bounded
        // wait is only the safety net for a wake that never came.
        val sessionConfig = config
        statusWatchJob =
            scope.launch(Dispatchers.IO) {
                var lastSeen = STATUS_CONNECTING
                var seenGeneration = 0L
                // A refusal this wake carried, whose list read is asked only once
                // the wake's edge is published: the read's answer decides the move
                // from the published state, and one that landed first found the
                // session still Connected and left it on the drained exit.
                var refusalUnread = false
                while (isActive) {
                    // Parks the thread in the engine for up to the fallback period,
                    // which is why this loop runs on IO and not on [dispatcher]: a
                    // single-thread dispatcher would starve every other transition.
                    seenGeneration =
                        platform.awaitStatusChange(seenGeneration, STATUS_WAKE_FALLBACK_MS)
                    if (!isActive) break
                    val code = platform.tunnelStatus()
                    // Read the datapath verdict BEFORE acting on the status. The
                    // egress verdict ends the session it fires on, in the same
                    // millisecond, so a reading taken after the drop branch would
                    // never see it and the detection would be invisible above the
                    // FFI. Taken first, it keeps the card saying "interrupted"
                    // while the fail-closed policy blocks and redials.
                    //
                    // A dead datapath and a dead egress are both wedges; a
                    // large-frame degradation is a last-mile shrink with its own
                    // handling and must not read as one.
                    val health = platform.pathHealth()
                    val wedged =
                        health == PATH_HEALTH_DEGRADED_BOTH || health == PATH_HEALTH_EGRESS_DEAD
                    if (wedged != _pathWedged.value) _pathWedged.value = wedged
                    val reducedMtu = platform.effectiveMtu().takeIf { it > 0 }
                    if (reducedMtu != _effectiveMtu.value) _effectiveMtu.value = reducedMtu
                    val sealed = platform.postQuantumSealed()
                    if (sealed != _postQuantumSealed.value) _postQuantumSealed.value = sealed
                    val carrier = platform.overCarrier()
                    if (carrier != _overCarrier.value) _overCarrier.value = carrier
                    // A refused dial (a drain closing the setup) reads the list, so
                    // the drain it may show moves the session.
                    val refusals = platform.dialRefusals()
                    if (refusals > refusalsSeen) {
                        refusalsSeen = refusals
                        refusalUnread = code != STATUS_CONNECTED
                    }
                    if (code != lastSeen) {
                        lastSeen = code
                        Logger.i("WarrenQuinnAdapter: native status $code")
                        if (
                            code == STATUS_DISCONNECTED ||
                                code == STATUS_NO_SESSION_TOKEN ||
                                code < 0
                        ) {
                            // Rust task ended (clean exit or error). Engage the
                            // kill switch on an unexpected drop under lockdown;
                            // otherwise release and stop polling. A session no
                            // token admitted is such a drop, named: the refresh
                            // can bring tokens, and the screens offer the
                            // account's devices on its cause.
                            val reason =
                                when {
                                    code < 0 -> "native status code $code"
                                    code == STATUS_NO_SESSION_TOKEN -> NO_SESSION_TOKEN_REASON
                                    else -> "tunnel disconnected"
                                }
                            var escalatedHandover = false
                            lock.withLock {
                                if (userInitiatedDisconnect) {
                                    _state.value = WarrenTunnelState.Disconnected
                                } else if (handoverNotified) {
                                    // The migration watchdog escalated: the path is
                                    // dead on the network we just moved onto, so a
                                    // fresh dial is the answer, not the generic drop
                                    // policy (which would release traffic outright
                                    // when lockdown is off).
                                    handoverNotified = false
                                    escalatedHandover = true
                                    _state.value = reconnectingFrom(sessionConfig)
                                } else {
                                    onSessionDown(sessionConfig, reason)
                                }
                            }
                            // Off-lock: the fallback takes it in its own coroutine.
                            if (escalatedHandover) {
                                Logger.i(
                                    "WarrenQuinnAdapter: migration watchdog escalated; " +
                                        "falling back to a full reconnect",
                                )
                                scheduleHandoverReconnect()
                            }
                            break
                        }
                        if (code == STATUS_EXIT_LEAVING) {
                            // The exit is leaving (a maintenance drain it
                            // announced, or its refusal of a one-hop dial): fail
                            // over to another exit at once, without the drop grace
                            // and without counting a drop.
                            var failOverNow = false
                            lock.withLock {
                                if (userInitiatedDisconnect) {
                                    _state.value = WarrenTunnelState.Disconnected
                                } else if (exitLeftSinceConnected) {
                                    onSessionDown(sessionConfig, "exit leaving again")
                                } else {
                                    exitLeftSinceConnected = true
                                    failOverNow = true
                                    _state.value = reconnectingFrom(sessionConfig)
                                }
                            }
                            if (failOverNow) scheduleExitFailover()
                            break
                        }
                        if (code == STATUS_EXIT_BELOW_FLOOR) {
                            // The exit offers no seal at the floor: its signed
                            // descriptor carries no post-quantum key, so a redial
                            // meets the same refusal. Another exit the pin allows
                            // takes the session at once, as off a leaving exit,
                            // with no drop counted and no exit-down report (the
                            // exit is up, it has to be updated). A pinned exit is
                            // never replaced: the session ends on its named reason.
                            var failOverNow = false
                            lock.withLock {
                                if (userInitiatedDisconnect) {
                                    _state.value = WarrenTunnelState.Disconnected
                                } else if (
                                    !floorRefusedSinceConnected && hasFailoverExit(sessionConfig)
                                ) {
                                    floorRefusedSinceConnected = true
                                    failOverNow = true
                                    _state.value = reconnectingFrom(sessionConfig)
                                } else {
                                    onTerminalRefusal(sessionConfig, EXIT_BELOW_FLOOR_REASON)
                                }
                            }
                            if (failOverNow) scheduleExitFailover()
                            break
                        }
                        if (code == STATUS_BANNED) {
                            // Terminal like an expiry: the wallet is suspended
                            // and no exit admits it before
                            // the ban lapses. The verdict says for what and until
                            // when.
                            val verdict = BanVerdict.parse(platform.banVerdict())
                            lock.withLock {
                                if (userInitiatedDisconnect) {
                                    _state.value = WarrenTunnelState.Disconnected
                                } else {
                                    onSessionBanned(sessionConfig, verdict)
                                }
                            }
                            break
                        }
                        if (code == STATUS_DEVICE_REVOKED || code == STATUS_ACCOUNT_CLOSED) {
                            // Another device of the account revoked this one, or
                            // the account moved to another recovery phrase.
                            // Not a drop: the wallet leaves
                            // the device next, so nothing may redial and a kill
                            // switch would hold the phone offline for an app with
                            // no account. The tunnel comes down as on a
                            // disconnect, lockdown or not.
                            Logger.w(
                                "WarrenQuinnAdapter: device revoked or account closed; " +
                                    "tearing the tunnel down",
                            )
                            endListWork()
                            lock.withLock {
                                teardownLocked()
                                activeMnemonic?.close()
                                activeMnemonic = null
                            }
                            break
                        }
                        if (code == STATUS_DEVICE_LIMIT || code == STATUS_CLOCK_SKEW) {
                            // Terminal like an expiry: the account already uses
                            // its maximum number of devices, or two exits refused
                            // this device's time, and a redial meets the same
                            // refusal until the user acts.
                            val reason =
                                if (code == STATUS_CLOCK_SKEW) CLOCK_SKEW_REASON
                                else DEVICE_LIMIT_REASON
                            lock.withLock {
                                if (userInitiatedDisconnect) {
                                    _state.value = WarrenTunnelState.Disconnected
                                } else {
                                    onTerminalRefusal(sessionConfig, reason)
                                }
                            }
                            break
                        }
                        if (code == STATUS_NO_REACHABLE_ENTRY) {
                            // The engine's kernel probe found no entry this
                            // network routes (topic 210). Blocked like any drop,
                            // under its own cause, and redialed once the network
                            // changes: the same network meets the same verdict.
                            lock.withLock {
                                if (userInitiatedDisconnect) {
                                    _state.value = WarrenTunnelState.Disconnected
                                } else {
                                    onNoReachableEntry(sessionConfig)
                                }
                            }
                            break
                        }
                        if (code == STATUS_UNAUTHORIZED) {
                            // Terminal: the exit refused the account (lapsed /
                            // revoked subscription). Retrying cannot recover it,
                            // so engage the kill switch per lockdown policy but
                            // stop the reconnect loop and surface "expired".
                            lock.withLock {
                                if (userInitiatedDisconnect) {
                                    _state.value = WarrenTunnelState.Disconnected
                                } else {
                                    onSessionExpired(sessionConfig)
                                }
                            }
                            break
                        }
                        // A teardown that started while this wake was in flight
                        // owns the state now, so the edge is dropped rather than
                        // published: the card would otherwise go back to a green
                        // Connected over a session whose native tunnel is already
                        // gone. The two race by construction, because the bounded
                        // system-revoke disconnect hands its teardown to the
                        // adapter's own scope and returns.
                        lock.withLock {
                            if (!userInitiatedDisconnect) {
                                // A real connection settles the network: forget
                                // prior drops so a later isolated drop is not
                                // mistaken for the tail of an earlier flap.
                                // The engine redials a lost session: the
                                // outage reads start, as on the desktop.
                                if (code == STATUS_RECONNECTING) {
                                    listReads?.onOutage()
                                    pinFallback?.pause()
                                }
                                if (code == STATUS_CONNECTED) {
                                    // A tunnel carries traffic: no outside read
                                    // starts, and the engine's own status, set the
                                    // moment it connected, refuses the connect of
                                    // one under way; one that connected first
                                    // finishes.
                                    listReads?.onTunnelUp()
                                    // Outside the pin the user chose, the way back
                                    // starts; on it, it ends.
                                    pinFallback?.onConnected(
                                        offPinKey(sessionConfig) ?: entryOffPinKey(sessionConfig),
                                    )
                                    // The migration landed (or a redial did): a
                                    // later disconnect is no longer this handover's
                                    // escalation.
                                    handoverNotified = false
                                    exitLeftSinceConnected = false
                                    floorRefusedSinceConnected = false
                                    flapDetector.reset()
                                    if (autoRecovery.onConnected()) {
                                        Logger.i("WarrenQuinnAdapter: automatic recovery landed")
                                    }
                                    if (pendingFailover) {
                                        pendingFailover = false
                                        _failoverCount.value += 1
                                        Logger.i(
                                            "WarrenQuinnAdapter: failover landed on an " +
                                                "alternative exit",
                                        )
                                    }
                                }
                                _state.value = statusFromCode(code, sessionConfig)
                            }
                        }
                    }
                    if (refusalUnread) {
                        refusalUnread = false
                        listReads?.onRefusal()
                    }
                    // Mirror the live NAT-PMP status; its transitions ride the
                    // same wake.
                    val np = platform.natPmpStatus()
                    if (np != _natPmpStatus.value) _natPmpStatus.value = np
                    val routes = platform.appRoutesStatus()
                    if (routes != _appRoutesStatus.value) _appRoutesStatus.value = routes
                    // Sum the native in-session redials with the adapter's own
                    // retry-loop recoveries; a redial that lands wakes this loop
                    // even though it has no status edge of its own.
                    val recoveries = platform.autoRecoveryCount() + autoRecovery.count
                    if (recoveries != _autoRecoveryCount.value) {
                        _autoRecoveryCount.value = recoveries
                        _lastAutoRecoveryAtMs.value = elapsedRealtimeMs()
                    }
                }
                // An edge that ended the watch has published its state too.
                if (refusalUnread) listReads?.onRefusal()
            }

        // Register a NetworkCallback for handover-triggered reconnect
        // (Wi-Fi <-> cellular <-> ethernet). The reconnect happens
        // off-lock via `triggerHandoverReconnect` so the callback returns
        // immediately to the ConnectivityManager.
        registerNetworkCallback()
    }

    /**
     * Tear down the active Quinn session and immediately reconnect using the cached
     * [activeConfig] + [activeMnemonic]. Used by the user- facing Reconnect button (and by the OS
     * handover flow); does NOT re-prompt for biometric auth because we have the mnemonic still in
     * process memory from the prior connect.
     *
     * No-op when there is no active session; the user must use the normal connect flow in that
     * case.
     */

    /**
     * Waits for the session just torn down to actually finish winding down.
     *
     * The desktop daemon sequences a relay switch through a Disconnecting state that awaits the
     * tunnel close event before reconnecting. Android used to signal the cancel and dial ~40 ms
     * later, so the new session registered on the exit while the old one still held the sticky
     * inner IP; the exit's takeover rule then decided which of the two kept the downlink, and the
     * fresh session could be left black-holed. Bounded so a session that refuses to die can never
     * wedge the reconnect: dialling late is better than not dialling.
     */
    private suspend fun awaitPreviousSessionClosed() {
        // Blocking native wait; the callers already sit on [dispatcher].
        val closed = platform.awaitTunnelClosed(SESSION_CLOSE_TIMEOUT_MS)
        if (!closed) {
            Logger.w("WarrenQuinnAdapter: previous session still closing, dialling anyway")
        }
        // The local task finishing means the CONNECTION_CLOSE was SENT, not
        // that the exit has processed it, and the exit only releases the
        // sticky inner IP once it has. Desktop gets this settle for free: its
        // Disconnecting state also tears down routes and firewall rules, which
        // takes far longer than one RTT. Here the wind-down is ~200 ms, so
        // without an explicit settle a switch still raced the exit 2 times in 6.
        delay(PEER_CLOSE_SETTLE_MS)
    }

    suspend fun reconnect() =
        withContext(dispatcher) {
            val config = activeConfig
            val mnemonic = activeMnemonic
            if (config == null || mnemonic == null) {
                Logger.w("WarrenQuinnAdapter: reconnect() called without an active session")
                return@withContext
            }
            val stops = lock.withLock {
                teardownLocked(redialOf = config)
                userStops
            }
            awaitPreviousSessionClosed()
            // Reuse the same owned Mnemonic instance (connect() detects identity
            // and does not re-store or wipe it).
            connectLocked(config, mnemonic, queuedAfterStops = stops)
        }

    /**
     * Tear down the active session and reconnect with a freshly built [newConfig], reusing the
     * cached [activeMnemonic] (no biometric re-prompt). Unlike [reconnect], this applies settings
     * changed since the last connect (exit relay, entry country, DAITA, NAT-PMP, DNS, ...) by
     * swapping in a config the caller rebuilt from the current settings.
     *
     * No-op when there is no active session (no cached mnemonic to reuse); the user must use the
     * normal connect flow in that case.
     */
    suspend fun reconnectWith(newConfig: WarrenTunnelConfig) =
        withContext(dispatcher) {
            val mnemonic = activeMnemonic
            if (mnemonic == null) {
                Logger.w("WarrenQuinnAdapter: reconnectWith() called without an active session")
                return@withContext
            }
            val stops = lock.withLock {
                teardownLocked(redialOf = newConfig)
                userStops
            }
            awaitPreviousSessionClosed()
            // teardownLocked() clears activeConfig but keeps activeMnemonic, so the
            // instance we captured is still the session's own: connect() detects the
            // identity and does not re-store or wipe it.
            connectLocked(newConfig, mnemonic, queuedAfterStops = stops)
        }

    /**
     * [holdLockedApps] off leaves the locked apps without their blackhole: for a system revoke,
     * where the VPN slot is another app's, and for the service's destruction, which would leave an
     * interface with no owner.
     */
    suspend fun disconnect(holdLockedApps: Boolean = true) =
        withContext(dispatcher) {
            // No tunnel is wanted: no read of the list goes out.
            listReads?.stop()
            pinFallback?.stop()
            lock.withLock {
                userStops++
                teardownLocked(holdLockedApps = holdLockedApps)
                // User teardown is terminal: wipe the cached mnemonic.
                activeMnemonic?.close()
                activeMnemonic = null
            }
        }

    /**
     * [disconnect] without waiting for it, on the adapter's own scope. For the service's
     * `onDestroy`, whose lifecycle scope is already cancelled by the time it runs and which must
     * not block the main thread on the teardown.
     */
    fun disconnectInBackground(): Job = scope.launch { disconnect(holdLockedApps = false) }

    /**
     * [disconnect] bounded by [timeoutMs], for the system revoke: its caller must return promptly,
     * and must not leave a session behind. A teardown that could not start within the bound (a dial
     * holding the lock in the native connect, which on a cold runtime outlasts it) is not abandoned
     * with the session and the recovery phrase still live: it is handed to the adapter's own scope
     * and runs the moment the lock frees. Returns whether the teardown completed within the bound.
     */
    suspend fun disconnectWithin(timeoutMs: Long, holdLockedApps: Boolean = true): Boolean {
        val completed = withTimeoutOrNull(timeoutMs) { disconnect(holdLockedApps) } != null
        if (!completed) scope.launch { disconnect(holdLockedApps) }
        return completed
    }

    /**
     * Tear down the active session (cancel polling, drop the JNI tunnel and TUN fd, clear the
     * blackhole) and return to [WarrenTunnelState.Disconnected]. Must be called holding [lock].
     * Does NOT wipe [activeMnemonic] so the reconnect path can reuse it; the public [disconnect]
     * wipes it after.
     *
     * [redialOf] marks a teardown a re-dial of that config is already queued behind: the card reads
     * it as a connection in progress rather than a disconnect, and the user still wants the VPN, so
     * the session's interface stays as the hold (its pump stops with the session, so it drops
     * everything) until [connectLocked] dials the next session on it, and no interface is swapped
     * (see [interfaceFor]). A kill-switch blackhole up already is kept as it is.
     */
    private fun teardownLocked(
        redialOf: WarrenTunnelConfig? = null,
        holdLockedApps: Boolean = true,
    ) {
        val reconnecting = redialOf != null
        // The native teardown and the fd juggling below take real time, and the
        // card must not keep offering a live Connect (or a green Connected)
        // while the tunnel is coming down.
        _state.value = WarrenTunnelState.Disconnecting(reconnecting)
        // Intentional teardown: release traffic instead of engaging the
        // kill switch.
        userInitiatedDisconnect = true
        handoverNotified = false
        exitLeftSinceConnected = false
        floorRefusedSinceConnected = false
        flapDetector.reset()
        // A user action clears any pending recovery attribution: whatever
        // connects next is not an automatic recovery, nor a failover.
        autoRecovery.onUserAction()
        pendingFailover = false
        unregisterNetworkCallback()
        pendingHandover?.cancel()
        pendingHandover = null
        // The app's own API connections close while the session still carries
        // them, before the stop below.
        if (redialOf != null) platform.retireApiPool()
        platform.disconnectTunnel()
        // Up before the interfaces below close, so the locked apps never reach
        // the bare network in between. A re-dial's blackhole holds them already
        // (every app, or an include-only list they are on), and a guard
        // established now would replace it.
        when {
            !reconnecting -> if (holdLockedApps) holdLockedAppsLocked() else releaseLockGuard()
            // A re-dial from no interface at all.
            blockingFd == null && activeFd == null -> holdLockedAppsLocked()
        }
        statusWatchJob?.cancel()
        statusWatchJob = null
        // Before a re-dial the session's interface stays as the hold: its pump
        // stops with the session, so it drops everything, and no interface is
        // swapped (see [interfaceFor]). A kill-switch blackhole up already
        // is the hold instead.
        if (!reconnecting || blockingFd != null) {
            activeFd?.close()
            activeFd = null
            activePlan = null
            activeUids = emptyMap()
        }
        if (!reconnecting) exitBlockingMode()
        activeConfig = null
        datapathNetwork = null
        datapathNetworkSeen = false
        _natPmpStatus.value = NATPMP_IDLE
        _appRoutesStatus.value = APP_ROUTES_NONE
        _effectiveMtu.value = null
        _postQuantumSealed.value = false
        _overCarrier.value = false
        _state.value = WarrenTunnelState.Disconnected
    }

    /**
     * The interface a dial goes on: the one the session before held, when this dial's [plan] is the
     * same, and a new one otherwise.
     *
     * No interface is swapped while the user wants the VPN. Every `establish()` over an interface
     * of this app replaces it in place, and while Android moves the VPN's per-app rules from the
     * old interface to the new one there is a moment, a few milliseconds, in which a packet finds
     * no rule and leaves on the physical network: a capture on the emulator showed a shell user's
     * ICMP echo leave on wlan0 3.5 ms after a blackhole replaced the live interface, and other
     * apps' resets and a DNS query at a multihop reconnect. So a reconnect, a move and a handover
     * keep the session's own interface as the hold (its pump stops with the session, so it drops
     * everything), and the next session dials on it.
     */
    private fun interfaceFor(
        plan: WarrenTunInterfacePlan,
        uids: Map<String, Int?>,
    ): HeldInterface? {
        activeFd
            ?.takeIf { holdsPlan(plan, uids) }
            ?.let(::dupOrNull)
            ?.let {
                return HeldInterface(it, reused = true)
            }
        return platform.establish(plan)?.let { HeldInterface(it, reused = false) }
    }

    /** A handle on the interface a dial runs on, and whether it is the held one. */
    private class HeldInterface(val fd: ParcelFileDescriptor, val reused: Boolean)

    /**
     * Whether the held interface routes as [plan] would: the same plan, and the same UIDs for the
     * apps it lists, since Android captured those UIDs when it was established and does not follow
     * a listed app installed or reinstalled since (measured on the emulator, 2026-12-02: an
     * included app installed after the connect stayed outside the VPN).
     */
    private fun holdsPlan(
        plan: WarrenTunInterfacePlan,
        uids: Map<String, Int?> = uidsOf(plan),
    ): Boolean = activeFd != null && plan == activePlan && uids == activeUids

    /** The UIDs of the apps [plan] lists by name, null for one not installed. */
    private fun uidsOf(plan: WarrenTunInterfacePlan): Map<String, Int?> =
        when (val routing = plan.appRouting) {
            is AppRouting.OnlyFor -> routing.packages.associateWith(platform::uidOf)
            is AppRouting.Bypass -> routing.packages.associateWith(platform::uidOf)
            AppRouting.AllApps -> emptyMap()
        }

    /**
     * An app was installed, removed or reinstalled. When the held interface no longer routes as the
     * current selection would (a listed app appeared, left, or came back under another UID), the
     * session dials again on an interface established for it, or the blackhole up is replaced:
     * otherwise an app the user put in the tunnel would run outside it until the next manual
     * reconnect.
     */
    fun onPackagesChanged() {
        scope.launch {
            val stale = lock.withLock {
                val config = activeConfig ?: return@withLock false
                activeFd != null &&
                    !holdsPlan(planTunInterface(config, appRouting = currentAppRouting()))
            }
            when {
                stale && _state.value is WarrenTunnelState.Connected -> {
                    Logger.i("an app the tunnel lists changed; re-establishing tunnel")
                    reconnect()
                }
                else -> refreshBlackhole()
            }
        }
    }

    private fun dupOrNull(fd: ParcelFileDescriptor): ParcelFileDescriptor? =
        try {
            fd.dup()
        } catch (e: IOException) {
            Logger.w(throwable = e) { "could not reuse the held interface; establishing one" }
            null
        }

    /**
     * Handle the active tunnel going down. Must be called holding [lock].
     *
     * When [WarrenTunnelConfig.lockdownMode] is on and the drop was not user-initiated, establish a
     * blackhole interface (kill switch) so traffic stays blocked, then schedule a reconnect.
     * Otherwise surface a [WarrenTunnelState.Failed] and release traffic.
     */
    private fun onSessionDown(config: WarrenTunnelConfig, reason: String) {
        // CRITICAL (fail-closed): do NOT close activeFd here. Closing the only
        // TUN before a replacement is up opens a leak window (and a permanent
        // leak if the replacement fails to establish). The TUN is closed only
        // once a successor interface is confirmed up (enterBlockingMode) or the
        // user explicitly released traffic (RELEASE below). An active TUN whose
        // pump has died still drops everything, so keeping it is leak-safe.
        _natPmpStatus.value = NATPMP_IDLE
        _appRoutesStatus.value = APP_ROUTES_NONE
        _effectiveMtu.value = null
        _postQuantumSealed.value = false
        _overCarrier.value = false
        // Only an unexpected drop counts as a flap; a user teardown must not
        // record one. The blackhole-up-FIRST behaviour (block, then retry) is
        // the Mullvad fail-closed model and lives in KillSwitchPolicy.
        val flapping = !userInitiatedDisconnect && flapDetector.recordDrop(elapsedRealtimeMs())
        when (KillSwitchPolicy.decide(userInitiatedDisconnect, flapping, failsClosed(config))) {
            KillSwitchAction.RELEASE -> {
                // The one path that returns traffic to the bare network. It
                // runs for a user teardown, and with lockdown mode off for a
                // tunnel the flap guard gave up on, with nobody asking: that
                // case is named in the state so the UI tells the user the
                // traffic left the VPN and how to stay blocked instead.
                Logger.w("WarrenQuinnAdapter: releasing traffic ($reason)")
                releaseTraffic()
                _state.value = WarrenTunnelState.Failed(reason, flapping = flapping)
            }
            KillSwitchAction.PARK -> {
                // Kill switch on and flapping: stay blocked until the user
                // acts. The network callback stays registered so a genuine
                // handover or a user reconnect resumes the normal flow.
                Logger.w("WarrenQuinnAdapter: tunnel flapping, parking ($reason)")
                enterBlockingMode(config, reason, flapping = true)
                listReads?.onOutage()
                pinFallback?.pause()
            }
            KillSwitchAction.BLOCK_AND_RETRY -> {
                enterBlockingMode(config, reason)
                listReads?.onOutage()
                pinFallback?.pause()
                scheduleDropReconnect(config)
            }
        }
    }

    /**
     * Establish (or keep) a kill-switch blackhole interface that captures all traffic but pumps
     * nothing, so it is dropped instead of leaking to the physical network. Must be called holding
     * [lock].
     *
     * Fail-closed ordering: the blackhole is established BEFORE the stale active TUN is closed (on
     * Android `establish()` atomically replaces the current interface, so there is never a window
     * with no TUN). If the blackhole cannot be established, the existing active TUN is KEPT (its
     * pump is dead, so it already drops everything) rather than torn down, so traffic still cannot
     * leak.
     */
    private fun enterBlockingMode(
        config: WarrenTunnelConfig,
        reason: String,
        flapping: Boolean = false,
        expired: Boolean = false,
        banLapsesAtUnixSecs: Long? = null,
    ) {
        if (blockingFd == null && holdsLikeBlackhole()) {
            // The dead session's interface captures every app and every
            // address, as the blackhole would: it stays as the kill switch, so
            // no interface is swapped (see [interfaceFor]).
            releaseLockGuard()
            Logger.w(
                "WarrenQuinnAdapter: lockdown engaged on the session's own interface ($reason)",
            )
        } else if (blockingFd == null) {
            val plan = blackholePlan(config)
            val uids = uidsOf(plan)
            val fd = platform.establish(plan)
            if (fd == null) {
                // Could not stand up the dedicated blackhole. Keep whatever
                // interface is currently up (the active TUN with a dead pump)
                // as the fail-closed blackhole - do NOT close it. Traffic stays
                // captured and dropped; we are still blocked, never leaking.
                Logger.e(
                    "WarrenQuinnAdapter: blackhole establish failed; keeping current " +
                        "interface as fail-closed blackhole ($reason)",
                )
                _state.value =
                    WarrenTunnelState.Blocking(
                        reason,
                        flapping,
                        expired,
                        banLapsesAtUnixSecs = banLapsesAtUnixSecs,
                    )
                return
            }
            blockingFd = fd
            blockingPlan = plan
            blockingUids = uids
            // The blackhole atomically replaced the active interface; the old
            // active fd is now stale, so close it (the interface itself stays
            // up as the blackhole). It holds the locked apps as well (every app,
            // or an include-only list they are on), so their own one can go.
            activeFd?.close()
            activeFd = null
            activePlan = null
            activeUids = emptyMap()
            releaseLockGuard()
            Logger.w("WarrenQuinnAdapter: lockdown engaged, traffic blocked ($reason)")
        }
        _state.value =
            WarrenTunnelState.Blocking(
                reason,
                flapping,
                expired,
                banLapsesAtUnixSecs = banLapsesAtUnixSecs,
            )
    }

    /**
     * Handle the exit refusing the account (lapsed / revoked subscription). Must be called holding
     * [lock]. Unlike [onSessionDown] this NEVER schedules a reconnect: retrying the same
     * unauthorized account just re-hits the rejection (a reconnect storm). Under lockdown the kill
     * switch stays engaged (fail-closed, no leak) with an "expired" cause; without lockdown,
     * traffic is released and a non-blocking expired error is surfaced. The user recovers by
     * renewing then reconnecting.
     */
    private fun onSessionExpired(config: WarrenTunnelConfig) {
        endListWork()
        _natPmpStatus.value = NATPMP_IDLE
        _appRoutesStatus.value = APP_ROUTES_NONE
        _effectiveMtu.value = null
        _postQuantumSealed.value = false
        _overCarrier.value = false
        flapDetector.reset()
        if (failsClosed(config)) {
            Logger.w("WarrenQuinnAdapter: account unauthorized; blocking (subscription expired)")
            enterBlockingMode(config, "subscription expired", flapping = false, expired = true)
        } else {
            Logger.w("WarrenQuinnAdapter: account unauthorized; releasing (subscription expired)")
            releaseTraffic()
            _state.value = WarrenTunnelState.Failed("subscription expired", expired = true)
        }
    }

    /**
     * Handle a refusal no redial lifts (another device past the account's limit, or a device clock
     * two exits refused) the way [onSessionExpired] handles a lapsed subscription: never a
     * reconnect, the kill switch kept when the session fails closed, traffic released otherwise.
     * The state carries [reason], whose leading token (`[TOO_MANY_CONNECTIONS]`, `[CLOCK_SKEW]`)
     * the card names the cause from. Must be called holding [lock].
     */
    private fun onTerminalRefusal(config: WarrenTunnelConfig, reason: String) {
        endListWork()
        _natPmpStatus.value = NATPMP_IDLE
        _effectiveMtu.value = null
        _postQuantumSealed.value = false
        _overCarrier.value = false
        flapDetector.reset()
        if (failsClosed(config)) {
            Logger.w("WarrenQuinnAdapter: terminal refusal; blocking")
            enterBlockingMode(config, reason)
        } else {
            Logger.w("WarrenQuinnAdapter: terminal refusal; releasing")
            releaseTraffic()
            _state.value = WarrenTunnelState.Failed(reason)
        }
    }

    /**
     * Handle the engine finding no entry this network routes: every entry the circuit may use
     * publishes only address families the network does not carry. Blocked as any unexpected drop
     * is, never counted as a flap (the tunnel did not flap, the network cannot carry it), and
     * named, since the phone browses normally and a generic block reads as a Warren outage. The
     * redial waits for the network to change. Must be called holding [lock].
     */
    private fun onNoReachableEntry(config: WarrenTunnelConfig) {
        _natPmpStatus.value = NATPMP_IDLE
        _appRoutesStatus.value = APP_ROUTES_NONE
        _effectiveMtu.value = null
        _postQuantumSealed.value = false
        _overCarrier.value = false
        Logger.w("WarrenQuinnAdapter: no entry reachable on this network; blocking")
        enterBlockingMode(config, NO_DIALABLE_NETWORK)
        (_state.value as? WarrenTunnelState.Blocking)?.let {
            _state.value = it.copy(noDialableNetwork = true)
        }
        scheduleDropReconnect(config, afterNetworkChange = true)
    }

    /**
     * Handle a suspended wallet, the way [onSessionExpired] handles a lapsed one: never a
     * reconnect, the kill switch kept when the session fails closed (lockdown, or include-only,
     * whose blackhole strands nobody), traffic released otherwise. The state carries the verdict's
     * `[BANNED*]` reason and lapse, which the card reads the suspension from. Must be called
     * holding [lock].
     */
    private fun onSessionBanned(config: WarrenTunnelConfig, verdict: BanVerdict) {
        endListWork()
        _natPmpStatus.value = NATPMP_IDLE
        _appRoutesStatus.value = APP_ROUTES_NONE
        _effectiveMtu.value = null
        _postQuantumSealed.value = false
        _overCarrier.value = false
        flapDetector.reset()
        if (failsClosed(config)) {
            Logger.w("WarrenQuinnAdapter: account banned; blocking")
            enterBlockingMode(
                config,
                verdict.reason,
                banLapsesAtUnixSecs = verdict.lapsesAtUnixSecs,
            )
        } else {
            Logger.w("WarrenQuinnAdapter: account banned; releasing")
            releaseTraffic()
            _state.value =
                WarrenTunnelState.Failed(
                    verdict.reason,
                    banLapsesAtUnixSecs = verdict.lapsesAtUnixSecs,
                )
        }
    }

    /**
     * Hand traffic back to the bare network. Must be called holding [lock]. The native session is
     * retired first, as on every other teardown: the engine's slot must be clear for the next
     * connect, and the API connection pool it retires was opened through the interface about to go,
     * so a pool left standing would serve those dead sockets to the next request made before the
     * user reconnects. Then the TUN and any blackhole are dropped, and the session's recovery
     * phrase is wiped with them.
     */
    private fun releaseTraffic() {
        endListWork()
        platform.disconnectTunnel()
        // Every app but the locked ones: their blackhole is up before the
        // interfaces holding them close.
        holdLockedAppsLocked()
        activeFd?.close()
        activeFd = null
        activePlan = null
        exitBlockingMode()
        unregisterNetworkCallback()
        activeMnemonic?.close()
        activeMnemonic = null
    }

    /**
     * No redial will follow (traffic released, or a refusal no redial lifts): the list reads of an
     * outage and the way back to a pin stop, since no dial would use what they read.
     */
    private fun endListWork() {
        listReads?.stop()
        pinFallback?.stop()
    }

    /**
     * The pin key of the entry country [config] pinned, when the engine placed the session's entry
     * outside it (the list withdrew every entry there); the desktop counts that as leaving the pin
     * and shows the same notice.
     */
    private fun entryOffPinKey(config: WarrenTunnelConfig): String? =
        config.entryCountry
            ?.takeIf { it.isNotBlank() && config.multihopTwoHop && platform.entryOutsidePin() }
            ?.let { """{"kind":"entry","country":"${it.uppercase()}"}""" }

    /** Tear down the kill-switch blackhole interface, if any. */
    private fun exitBlockingMode() {
        blockingFd?.close()
        blockingFd = null
        blockingPlan = null
        blockingUids = emptyMap()
    }

    /**
     * After an unexpected drop, retry the real tunnel once the grace period elapses. The blackhole
     * interface stays up until [connect] confirms a new tunnel (it calls [exitBlockingMode] on
     * success), so there is no leak window between attempts. Repeated failures re-enter blocking
     * via [onSessionDown], forming a bounded retry loop.
     *
     * [afterNetworkChange] first waits for the connectivity to differ from what it is now, for a
     * failure the same network can only repeat.
     */
    private fun scheduleDropReconnect(
        config: WarrenTunnelConfig,
        afterNetworkChange: Boolean = false,
    ) {
        val mnemonic = activeMnemonic ?: return
        val stops = userStops
        val parkedOn = dialedOn ?: connectivity.value
        pendingHandover?.cancel()
        pendingHandover = scope.launch {
            autoRecovery.armAutomation()
            if (afterNetworkChange) {
                connectivity.first { it != parkedOn }
                Logger.i("WarrenQuinnAdapter: the network changed; dialing again")
            }
            delay(dropRetryGraceMs)
            awaitDialableNetwork()
            // Resolved after the wait, on the catalogue as it stands then: the
            // exit that dropped is excluded whenever the pin leaves a choice,
            // and redialled when it does not (desktop
            // `assemble_failover_for_attempt`).
            val next = failoverConfig(config) ?: config
            // The operator learns about this exit here, on the edge the daemon
            // reports from (`record_failover`): the retry has resolved, so the
            // exit that dropped is known and the report can name it. Fired
            // beside the dial rather than before it, so a slow POST never
            // delays the reconnect.
            reportExitDown(config, mnemonic)
            lock.withLock {
                if (userInitiatedDisconnect || stops != userStops) return@withLock
                statusWatchJob?.cancel()
                statusWatchJob = null
                // Reset so connect()'s guard passes; the blackhole stays up.
                _state.value = WarrenTunnelState.Disconnected
                pendingFailover = next.exitPubkeyHex != config.exitPubkeyHex
            }
            if (!userInitiatedDisconnect) connectLocked(next, mnemonic, queuedAfterStops = stops)
        }
    }

    /**
     * A read of the list landed while no tunnel carries traffic: when it withdraws the exit the
     * session keeps redialling (a drain, a stale mark, an exit it dropped) and the pin allows
     * another, the session moves there at once, the same way as off a leaving exit. When the pin
     * allows no other the session stays on its exit: Android never leaves a pinned location.
     */
    private suspend fun onListRead() {
        val move = lock.withLock {
            val config = activeConfig ?: return@withLock false
            !userInitiatedDisconnect &&
                _state.value !is WarrenTunnelState.Connected &&
                exitWithdrawn(config) &&
                hasFailoverExit(config)
        }
        if (move) {
            Logger.i("WarrenQuinnAdapter: the list read withdraws the exit; moving to another")
            scheduleExitFailover()
        }
    }

    /**
     * Tell the operator this client gave up on [dead]'s exit (`POST /v1/incidents/exit-down`), so
     * an Android-only outage reaches the exit-health feed instead of dying on the device. Best
     * effort in every sense: it runs off the retry's own coroutine, the native side budgets it
     * (three back to back, then one per 20 minutes) and answers a class, and nothing here can
     * affect the reconnect. A user teardown racing the report wipes the phrase under it, which is a
     * dropped telemetry point and not an error.
     */
    private fun reportExitDown(dead: WarrenTunnelConfig, mnemonic: Mnemonic) {
        scope.launch(Dispatchers.IO) {
            val outcome = runCatching {
                mnemonic.useAsString { phrase ->
                    platform.reportExitDown(phrase, dead.exitPubkeyHex)
                }
            }
            // The envelope carries a class and nothing the report named, so it
            // is safe to log whole; a failure to read the phrase is not.
            Logger.i(
                "WarrenQuinnAdapter: exit-down report ${outcome.getOrNull() ?: "not attempted"}",
            )
        }
    }

    private fun registerNetworkCallback() {
        if (networkCallback != null) return
        val callback =
            object : ConnectivityManager.NetworkCallback() {
                override fun onAvailable(network: Network) {
                    if (network == datapathNetwork) return
                    val baseline = !datapathNetworkSeen
                    datapathNetworkSeen = true
                    datapathNetwork = network
                    // The network the session already dials on is not a change.
                    if (!baseline) notifyMigrationWatchdog("underlying network changed")
                }

                override fun onLost(network: Network) {
                    if (network != datapathNetwork) return
                    datapathNetwork = null
                    // The system is free to report the loss BEFORE the replacement's
                    // onAvailable, and reading that replacement as a fresh session
                    // baseline would skip the migration silently. Losing the network
                    // that carries the datapath IS the change.
                    notifyMigrationWatchdog("underlying network lost")
                }
            }
        if (platform.registerNetworkCallback(callback)) networkCallback = callback
    }

    /**
     * Hand a change of the network carrying the datapath to the native migration watchdog, which
     * rebinds the live QUIC endpoint onto a fresh protected socket and revalidates the path in
     * about one RTT. Nothing is torn down here: the live TUN keeps holding the routes for the whole
     * migration, so there is no window to protect with a blackhole, and [scheduleHandoverReconnect]
     * runs only if the watchdog gives up.
     *
     * Notifying once too often costs one path probe the watchdog then declines to act on; not
     * notifying costs the whole migration, so a doubtful event is notified.
     */
    private fun notifyMigrationWatchdog(reason: String) {
        Logger.i(
            "WarrenQuinnAdapter: $reason; handing the handover to the migration watchdog",
        )
        handoverNotified = true
        platform.notifyNetworkChanged()
    }

    private fun unregisterNetworkCallback() {
        val cb = networkCallback ?: return
        platform.unregisterNetworkCallback(cb)
        networkCallback = null
    }

    /**
     * Handover fallback: tear down the current Quinn session and re-issue `connectTunnel` with the
     * cached config + mnemonic. Reached only when the native migration watchdog escalated, which
     * means it already spent its whole cascade (about 3 s of path probing, then up to 30 s of
     * forced redials) on the network we moved onto, so the grace here is short
     * ([HANDOVER_FALLBACK_GRACE_MS]): the settling time the old 15 s bought is long gone by the
     * time this runs.
     *
     * The call ORDER below is the leak-critical part and is pinned by
     * `WarrenQuinnAdapterTest.fallback poses blackhole before closing the tun`: a TUN always holds
     * the routes, and `activeFd` is closed only once the blocking one is established.
     */
    private fun scheduleHandoverReconnect() {
        val stops = userStops
        val config = activeConfig
        val mnemonic = activeMnemonic
        if (config == null || mnemonic == null) {
            Logger.w("scheduleHandoverReconnect: no active session to reconnect")
            return
        }
        pendingHandover?.cancel()
        pendingHandover = scope.launch {
            autoRecovery.armAutomation()
            // All shared-state mutation and the native teardown run under `lock`,
            // the same discipline as scheduleDropReconnect, so a concurrent
            // connect/disconnect/onSessionDown cannot interleave with this
            // handover (which previously mutated fds and _state off-lock).
            lock.withLock {
                if (userInitiatedDisconnect || stops != userStops) return@withLock
                _state.value = reconnectingFrom(config)
                platform.retireApiPool()
                // The session's interface stays as the hold across the reconnect
                // gap: its pump stops with the session, so it drops everything,
                // and no interface is swapped (see [interfaceFor]).
                // Stop the watch before the intentional teardown so the status
                // loop does not observe the DISCONNECTED transition and trip the
                // kill switch (this is an expected handover, not a drop).
                statusWatchJob?.cancel()
                statusWatchJob = null
                platform.disconnectTunnel()
                // Without a blocking TUN the live one is the only interface
                // holding the routes: it stays until connect() replaces it.
                if (blockingFd != null) {
                    activeFd?.close()
                    activeFd = null
                    activePlan = null
                }
                _state.value = WarrenTunnelState.Disconnected
            }
            delay(HANDOVER_FALLBACK_GRACE_MS)
            awaitDialableNetwork()
            // Re-check intent after the grace period: a user disconnect during
            // the wait cancels this job (teardownLocked cancels pendingHandover)
            // and flips the flag, so we must not reconnect over a user teardown.
            if (!userInitiatedDisconnect) connectLocked(config, mnemonic, queuedAfterStops = stops)
        }
    }

    /**
     * [config] telling the native session whether a maintenance drain of its exit has another exit
     * to fail over to (see [WarrenTunnelConfig.drainFailover]).
     */
    private fun withDrainFailover(config: WarrenTunnelConfig): WarrenTunnelConfig =
        config.copy(drainFailover = hasFailoverExit(config))

    /**
     * Leave an exit that is leaving for another one, at once: the same blackhole-first sequence as
     * [scheduleHandoverReconnect], then a dial to the failover exit with no grace. The exit is not
     * reported down: it was drained by the operator, or refused a dial while draining.
     */
    private fun scheduleExitFailover() = moveBehindBlackhole(failover = true) { failoverConfig(it) }

    /**
     * Move the session to the config [pick] names (null: the same one): the session stops, its
     * interface stays as the hold (its pump stops with it, so it drops everything) and the next
     * session dials on it, so nothing leaves outside a tunnel and no interface is swapped. A
     * kill-switch blackhole up already is the hold instead. [failover] counts the move as an exit
     * switch once it lands.
     */
    private fun moveBehindBlackhole(
        failover: Boolean,
        pick: (WarrenTunnelConfig) -> WarrenTunnelConfig?,
    ) {
        // Read before the session is: a disconnect from here on moves the count,
        // and the move below is dropped rather than applied to the session the
        // user connects next with this one's config and wiped phrase.
        val stops = userStops
        val config = activeConfig
        val mnemonic = activeMnemonic
        if (config == null || mnemonic == null) {
            Logger.w("scheduleExitFailover: no active session to fail over")
            return
        }
        pendingHandover?.cancel()
        pendingHandover = scope.launch {
            autoRecovery.armAutomation()
            val proceed = lock.withLock {
                if (userInitiatedDisconnect || stops != userStops) return@withLock false
                platform.retireApiPool()
                // The session's interface stays as the hold until the next
                // session dials on it: no interface is swapped (see
                // [interfaceFor]).
                statusWatchJob?.cancel()
                statusWatchJob = null
                platform.disconnectTunnel()
                // Without a blocking TUN the live one is the only interface
                // holding the routes: it stays until connect() replaces it.
                if (blockingFd != null) {
                    activeFd?.close()
                    activeFd = null
                    activePlan = null
                }
                _state.value = WarrenTunnelState.Disconnected
                true
            }
            if (!proceed) return@launch
            val next = pick(config) ?: config
            awaitDialableNetwork()
            lock.withLock {
                if (userInitiatedDisconnect) return@withLock
                pendingFailover = failover && next.exitPubkeyHex != config.exitPubkeyHex
            }
            if (!userInitiatedDisconnect) connectLocked(next, mnemonic, queuedAfterStops = stops)
        }
    }

    /**
     * Park the retry until the device has a network a relay dial can actually use (see
     * [canDialRelay]). Prevents the retry loop from burning dial attempts (and flap-detector
     * budget) while the device is offline or on a network sharing no address family with the fleet,
     * and resumes promptly on the online edge. Mirrors the desktop `Error(IsOffline)` family-gated
     * auto-reconnect.
     */
    private suspend fun awaitDialableNetwork() {
        val relays = relayFamilies
        if (connectivity.value.canDialRelay(relays)) return
        Logger.i(
            "WarrenQuinnAdapter: no dialable network (offline, or no family the entries publish); " +
                "waiting for the online edge before reconnecting",
        )
        val parkedOver = nameTheParkedNetwork()
        connectivity.first { it.canDialRelay(relays) }
        restoreAfterPark(parkedOver)
        Logger.i("WarrenQuinnAdapter: dialable network is back; reconnecting")
    }

    /**
     * Tell the user why their traffic is blocked while the retry is parked on a network no relay
     * can be dialed from. Without this the kill switch holds the phone offline under a generic
     * message, and nothing on the screen says the wait cannot end on this network (topic 210,
     * 2026-09-20).
     *
     * Returns the state it replaced, for [restoreAfterPark]: the reconnect that follows the wait
     * runs through [connectLocked], whose guard only passes on [WarrenTunnelState.Disconnected], so
     * this decoration must never outlive the park.
     */
    private suspend fun nameTheParkedNetwork(): WarrenTunnelState? {
        if (!connectivity.value.isOnlineWithNoDialableFamily(relayFamilies)) return null
        return lock.withLock {
            if (userInitiatedDisconnect) return@withLock null
            val previous = _state.value
            when {
                previous is WarrenTunnelState.Blocking ->
                    _state.value = previous.copy(noDialableNetwork = true)
                // A move or a handover parks with the session's interface held
                // (or a blackhole up) and the state already reset to
                // Disconnected, so the blocked phone has no Blocking state to
                // decorate: state one.
                blockingFd != null || activeFd != null ->
                    _state.value =
                        WarrenTunnelState.Blocking(
                            reason = NO_DIALABLE_NETWORK,
                            noDialableNetwork = true,
                        )
                // Traffic is not blocked (no lockdown): the user is on the bare
                // network and has nothing to be told.
                else -> return@withLock null
            }
            previous
        }
    }

    private suspend fun restoreAfterPark(previous: WarrenTunnelState?) {
        val restore = previous ?: return
        lock.withLock {
            // Only ever undo our own decoration: a user disconnect or a fresh
            // connect during the wait owns the state now.
            val current = _state.value
            if (current is WarrenTunnelState.Blocking && current.noDialableNetwork) {
                _state.value = restore
            }
        }
    }

    // The dial in flight, described by the config it is dialling: the UI names
    // the exit and raises its chips from the first frame instead of guessing a
    // catalogue relay and correcting itself once the tunnel is up.
    private fun connectingFrom(config: WarrenTunnelConfig) =
        WarrenTunnelState.Connecting(
            exitEndpointHost = config.exitEndpoint,
            entryEndpointHost = config.entryHop?.relayEndpoint,
            multiHop = config.entryHop != null && config.multihopTwoHop,
            daita = config.daita != null,
            exitPubkeyHex = config.exitPubkeyHex,
        )

    private fun reconnectingFrom(config: WarrenTunnelConfig) =
        WarrenTunnelState.Reconnecting(
            exitEndpointHost = config.exitEndpoint,
            entryEndpointHost = config.entryHop?.relayEndpoint,
            multiHop = config.entryHop != null && config.multihopTwoHop,
            daita = config.daita != null,
            exitPubkeyHex = config.exitPubkeyHex,
        )

    private fun statusFromCode(code: Int, config: WarrenTunnelConfig): WarrenTunnelState =
        when (code) {
            STATUS_DISCONNECTED -> WarrenTunnelState.Disconnected
            STATUS_CONNECTING -> connectingFrom(config)
            STATUS_CONNECTED ->
                WarrenTunnelState.Connected(
                    exitId = config.exitPubkeyHex,
                    assignedNatPmpPort = null,
                    // Honest topology: entry_hop is always present (the tunnel
                    // rides the multi-hop wire), but a 1-hop circuit
                    // (multihopTwoHop == false) collapses onto one node, so it
                    // must NOT advertise the multi-hop indicator.
                    multiHop = config.entryHop != null && config.multihopTwoHop,
                    daita = config.daita != null,
                    exitEndpointHost = config.exitEndpoint,
                    entryEndpointHost = config.entryHop?.relayEndpoint,
                )
            STATUS_RECONNECTING -> reconnectingFrom(config)
            STATUS_UNAUTHORIZED -> WarrenTunnelState.Failed("subscription expired", expired = true)
            STATUS_BANNED -> WarrenTunnelState.Failed(BanVerdict.UNKNOWN.reason)
            STATUS_DEVICE_LIMIT -> WarrenTunnelState.Failed(DEVICE_LIMIT_REASON)
            STATUS_NO_SESSION_TOKEN -> WarrenTunnelState.Failed(NO_SESSION_TOKEN_REASON)
            STATUS_CLOCK_SKEW -> WarrenTunnelState.Failed(CLOCK_SKEW_REASON)
            STATUS_EXIT_BELOW_FLOOR -> WarrenTunnelState.Failed(EXIT_BELOW_FLOOR_REASON)
            else -> WarrenTunnelState.Failed("native status code $code")
        }

    private companion object {
        const val STATUS_DISCONNECTED = 0
        const val STATUS_CONNECTING = 1
        const val STATUS_CONNECTED = 2
        const val STATUS_RECONNECTING = 3

        // The exit refused the setup (not authorized: lapsed / revoked
        // subscription). Mirrors `warren_jni::tunnel::SessionStatus::Unauthorized`.
        const val STATUS_UNAUTHORIZED = 4

        // The exit is leaving: fail over at once. Mirrors
        // `warren_jni::redial::SessionStatus::ExitLeaving`.
        const val STATUS_EXIT_LEAVING = 5

        // The wallet is banned; `getBanVerdict` says why and until when.
        // Mirrors `warren_jni::redial::SessionStatus::Banned`.
        const val STATUS_BANNED = 6

        // The account already uses its maximum number of simultaneous
        // devices. Mirrors `warren_jni::redial::SessionStatus::DeviceLimit`.
        const val STATUS_DEVICE_LIMIT = 7

        // This network routes none of the entries the circuit may use.
        // Mirrors `warren_jni::redial::SessionStatus::NoReachableEntry`.
        const val STATUS_NO_REACHABLE_ENTRY = 8

        // A tokens-only session found no token the exit admits, for another
        // reason than every token being in use elsewhere. Mirrors
        // `warren_jni::redial::SessionStatus::NoSessionToken`.
        const val STATUS_NO_SESSION_TOKEN = 9

        // Another device of the account revoked this one. Mirrors
        // `warren_jni::redial::SessionStatus::DeviceRevoked`.
        const val STATUS_DEVICE_REVOKED = 10

        // Two different exits refused this device's time. Mirrors
        // `warren_jni::redial::SessionStatus::ClockSkew`.
        const val STATUS_CLOCK_SKEW = 11

        // The exit offers no seal at the session's floor. Mirrors
        // `warren_jni::redial::SessionStatus::ExitBelowFloor`.
        const val STATUS_EXIT_BELOW_FLOOR = 12

        // The API answered that the account moved to another recovery phrase.
        // Mirrors `warren_jni::redial::SessionStatus::AccountClosed`.
        const val STATUS_ACCOUNT_CLOSED = 13

        // Opens on the auth-failed token the desktop daemon blocks with for
        // the same cause.
        const val EXIT_BELOW_FLOOR_REASON =
            "[EXIT_BELOW_SEAL_FLOOR] the exit offers no post-quantum seal and no other exit " +
                "can serve; this exit must be updated"

        // Opens on the auth-failed token the desktop daemon blocks with for
        // the same cause.
        const val CLOCK_SKEW_REASON =
            "[CLOCK_SKEW] two exits refused this device's time; set the date and time to automatic"

        // Opens on the auth-failed token the desktop daemon blocks with for
        // the same cause.
        const val NO_SESSION_TOKEN_REASON =
            "[NO_SESSION_TOKEN] no session token the exit admits; other devices of the " +
                "account hold them"

        // The auth-failed token opening it is what ConnectionProxy maps to
        // `AuthFailedError.TooManyConnections`, as the desktop daemon does.
        const val DEVICE_LIMIT_REASON =
            "[TOO_MANY_CONNECTIONS] the account already uses its maximum number of " +
                "simultaneous devices"

        /**
         * Ceiling on one wait for a native status wake. The engine wakes the watch on every change,
         * so this only bounds the damage of a wake that was never delivered: long enough that an
         * idle session wakes about once a second instead of four times, short enough that a lost
         * transition still reaches the card within a blink.
         */
        const val STATUS_WAKE_FALLBACK_MS = 1_000L

        /**
         * Ceiling on the wait for a torn-down session to finish. Generous against a slow close,
         * short enough that a stuck session delays a reconnect by a noticeable blink rather than
         * stranding it.
         */
        const val SESSION_CLOSE_TIMEOUT_MS = 3_000L

        /**
         * Grace for the exit to process the close and release the sticky inner IP before the next
         * session registers. Comfortably above the client-to-exit RTT, and invisible next to the 21
         * s black-hole plus redial it prevents.
         */
        const val PEER_CLOSE_SETTLE_MS = 400L
        const val NATPMP_IDLE = "{\"state\":\"idle\"}"
        const val APP_ROUTES_NONE = "{\"routes\":[]}"

        /**
         * Reason carried by the blocked state the handover park raises when the network can dial no
         * relay. English, like every other reason here: it feeds the legacy String projection and
         * the problem report, never a user-facing surface (the UI reads `noDialableNetwork`).
         */
        const val NO_DIALABLE_NETWORK = "network carries no dialable address family"

        /**
         * Retry delay after an unexpected drop, mirroring warren-core `Backoff::HANDSHAKE` so the
         * new handshake aligns with the exit's expected re-handshake window. Unrelated to a
         * handover: nothing has probed the network before this wait.
         */
        const val DROP_RETRY_GRACE_MS = 15_000L

        /**
         * Retry delay on the handover fallback. The native migration watchdog has already spent its
         * 3 s probe window plus up to 30 s of forced redials on the new network before it escalates
         * here, so this only has to cover the interface teardown itself; `awaitDialableNetwork()`
         * still parks the dial until the device has a v4-bearing network.
         */
        const val HANDOVER_FALLBACK_GRACE_MS = 2_000L
    }
}
