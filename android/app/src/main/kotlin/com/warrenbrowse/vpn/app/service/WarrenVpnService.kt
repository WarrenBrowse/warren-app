package com.warrenbrowse.vpn.app.service

import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.net.ConnectivityManager
import android.os.Binder
import android.os.Build
import android.os.IBinder
import androidx.core.content.ContextCompat
import androidx.core.content.getSystemService
import androidx.lifecycle.lifecycleScope
import arrow.atomic.AtomicInt
import co.touchlab.kermit.Logger
import com.warrenbrowse.talpid.LifecycleVpnService
import com.warrenbrowse.vpn.app.connect.HeldVoucherRedeemer
import com.warrenbrowse.vpn.app.connect.RelayCatalog
import com.warrenbrowse.vpn.app.connect.WarrenConnectUseCase
import com.warrenbrowse.vpn.app.connectivity.WarrenConnectivityMonitor
import com.warrenbrowse.vpn.app.service.notifications.ForegroundNotificationManager
import com.warrenbrowse.vpn.app.standing.WarrenAccountStandingPoller
import com.warrenbrowse.vpn.di.vpnServiceModule
import com.warrenbrowse.vpn.jni.WarrenJni
import com.warrenbrowse.vpn.lib.common.constant.KEY_CONNECT_ACTION
import com.warrenbrowse.vpn.lib.common.constant.KEY_DISCONNECT_ACTION
import com.warrenbrowse.vpn.lib.common.constant.KEY_HOLD_LOCKED_APPS_ACTION
import com.warrenbrowse.vpn.lib.common.constant.KEY_RECONNECT_ACTION
import com.warrenbrowse.vpn.lib.common.constant.KEY_WARREN_CONNECT_QUINN_ACTION
import com.warrenbrowse.vpn.lib.common.constant.KEY_WARREN_TUNNEL_CONFIG_JSON
import com.warrenbrowse.vpn.lib.common.util.prepareVpnSafe
import com.warrenbrowse.vpn.lib.model.AppRouteStatusParser
import com.warrenbrowse.vpn.lib.pushnotification.NotificationChannelFactory
import com.warrenbrowse.vpn.lib.pushnotification.NotificationManager
import com.warrenbrowse.vpn.lib.repository.MnemonicCache
import com.warrenbrowse.vpn.lib.repository.UserPreferencesRepository
import com.warrenbrowse.vpn.lib.repository.WarrenLocalSettingsRepository
import com.warrenbrowse.vpn.lib.repository.WarrenTunnelStateProvider
import com.warrenbrowse.vpn.lib.usecase.DeviceRevocationUseCase
import com.warrenbrowse.vpn.receiver.util.shouldRestoreTunnelAfterUpdate
import java.time.Instant
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import org.koin.android.ext.android.getKoin
import org.koin.core.context.loadKoinModules

// The tunnel lifecycle is managed by `quinnAdapter`: `WarrenQuinnAdapter`
// builds and establishes the VpnService.Builder itself and owns its own
// ConnectivityManager handover hook.
class WarrenVpnService : LifecycleVpnService() {

    private lateinit var warrenConnectUseCase: WarrenConnectUseCase

    private lateinit var foregroundNotificationHandler: ForegroundNotificationManager

    /**
     * Warren Quinn adapter owns the entire tunnel lifecycle. Constructed in `onCreate` (it holds
     * the [android.net.VpnService] reference and the [android.net.ConnectivityManager] for handover
     * reconnect, both of which are unique to this service instance).
     *
     * This adapter is the only tunnel-state authority.
     */
    lateinit var quinnAdapter: WarrenQuinnAdapter
        private set

    private lateinit var quinnStateProxy: WarrenQuinnStateProxy

    private lateinit var connectivityMonitor: WarrenConnectivityMonitor

    private lateinit var relayCatalog: RelayCatalog

    // Count number of binds to know if the service is needed. If user actively using the VPN, a
    // bind from the system, should always be present.
    private val bindCount = AtomicInt()

    // "Country per app" names a flow's app after its uid's package: an install
    // or an uninstall may hand a uid to another package, which the engine must
    // attribute again rather than keep the route of the one before.
    private val packagesChanged =
        object : BroadcastReceiver() {
            override fun onReceive(context: Context, intent: Intent) {
                WarrenJni.notifyPackagesChanged()
                // The tunnel's interface captures the UIDs its listed apps
                // had when it was established: one installed or reinstalled
                // since needs a new interface.
                if (::quinnAdapter.isInitialized) quinnAdapter.onPackagesChanged()
            }
        }

    /**
     * The always-on and lockdown state last written to the preferences, so a connected state
     * re-emitted with new figures does not write it again.
     */
    private var recordedProtection: Pair<Boolean, Boolean>? = null

    private val physicalNetworks by lazy {
        PhysicalNetworks(getSystemService<ConnectivityManager>()!!)
    }

    /**
     * The physical network the native side resolves the API host on for its protected sockets (see
     * [PhysicalNetworks]); called by name from warren-jni, kept by the R8 rules.
     */
    fun physicalNetworkHandle(): Long = physicalNetworks.handle()

    /** [host] resolved on the physical network [network]; called by name from warren-jni. */
    fun resolveOnPhysicalNetwork(network: Long, host: String): String =
        physicalNetworks.resolve(network, host)

    override fun onCreate() {
        super.onCreate()
        Logger.i("WarrenVpnService: onCreate")

        registerPackagesChanged()
        // Follows the system's default physical network, the one protected
        // sockets leave on, so the native side resolves the API host there.
        physicalNetworks.start()

        loadKoinModules(listOf(vpnServiceModule))
        with(getKoin()) {
            // Needed to create all the notification channels
            get<NotificationChannelFactory>()

            foregroundNotificationHandler =
                ForegroundNotificationManager(this@WarrenVpnService, get())
            get<NotificationManager>()

            quinnStateProxy = get()
            warrenConnectUseCase = get()
            relayCatalog = get()
            connectivityMonitor = get()
        }

        // While this service is alive its VpnService.protect() backs the
        // monitor's underlying-network probe (the only truthful way to read
        // connectivity from under our own TUN). Cleared in onDestroy.
        connectivityMonitor.registerSocketProtector { socket -> protect(socket) }

        // Quinn adapter must outlive every connect/disconnect cycle, so
        // it is owned by the service and kept alive for the service's
        // lifetime; its own scope outlives even that, which is what lets
        // `onDestroy` hand it the final teardown without waiting.
        quinnAdapter =
            WarrenQuinnAdapter(
                vpnService = this,
                connectivityManager = getSystemService<ConnectivityManager>()!!,
                settings = getKoin().get(),
                connectivity = connectivityMonitor.connectivity,
                failoverConfig = warrenConnectUseCase::buildFailoverConfig,
                hasFailoverExit = warrenConnectUseCase::hasFailoverExit,
                listReadSchedule = JniListReadSchedule,
                readListOutsideTunnel = relayCatalog::refreshOutsideTunnel,
                exitWithdrawn = warrenConnectUseCase::exitWithdrawn,
                pinReturnRule = JniPinReturnRule,
                offPinKey = warrenConnectUseCase::offPinKey,
                readListInTunnel = relayCatalog::refreshInTunnel,
                pinServable = warrenConnectUseCase::pinServable,
                pinnedConfig = warrenConnectUseCase::pinnedConfig,
            )

        // Observe Quinn tunnel transitions:
        //   1. mirror every state into the process-wide proxy so any
        //      Composable can read it without binding the service;
        //   2. stop the foreground notification on non-blocking failure
        //      (mirrors the legacy `managementService.tunnelState`
        //      collector below, which targets a daemon that does not
        //      exist on Warren mobile).
        mirrorAdapterIntoProxy()
        launchAccountStanding()
        launchRevocationWatch()
        lifecycleScope.launch {
            quinnAdapter.state.collect { state ->
                quinnStateProxy.update(state)
                when (state) {
                    is WarrenTunnelState.Failed -> {
                        Logger.w("Quinn tunnel failed: ${state.reason}")
                        foregroundNotificationHandler.stopForegroundUnlessHolding()
                    }
                    is WarrenTunnelState.Connected -> recordAlwaysOnVpn()
                    is WarrenTunnelState.Blocking -> {
                        // Kill switch engaged: keep the service in the
                        // foreground so the blackhole interface stays up
                        // and traffic cannot leak.
                        Logger.w("Quinn tunnel blocking (lockdown): ${state.reason}")
                    }
                    else -> Unit
                }
            }
        }

        followLockedApps()

        // The Rust runtime and logger are the application's (`WarrenApplication`
        // initialises them before any component runs); the service starts
        // nothing of its own on the main thread.
    }

    /** Mirrors the adapter's live facts into the process-wide proxy the screens read. */
    private fun mirrorAdapterIntoProxy() {
        lifecycleScope.launch {
            quinnAdapter.natPmpStatus.collect { status ->
                quinnStateProxy.updateNatPmpStatus(status)
            }
        }
        lifecycleScope.launch {
            quinnAdapter.appRoutesStatus.collect { status ->
                quinnStateProxy.updateAppRoutes(AppRouteStatusParser.parse(status))
            }
        }
        lifecycleScope.launch {
            quinnAdapter.autoRecoveryCount.collect { count ->
                quinnStateProxy.updateAutoRecoveryCount(count)
            }
        }
        lifecycleScope.launch {
            quinnAdapter.pathWedged.collect { wedged -> quinnStateProxy.updatePathWedged(wedged) }
        }
        lifecycleScope.launch {
            quinnAdapter.pinFallbackActive.collect { active ->
                quinnStateProxy.updatePinFallbackActive(active)
            }
        }
        lifecycleScope.launch {
            quinnAdapter.effectiveMtu.collect { mtu -> quinnStateProxy.updateEffectiveMtu(mtu) }
        }
        lifecycleScope.launch {
            quinnAdapter.postQuantumSealed.collect { sealed ->
                quinnStateProxy.updatePostQuantumSealed(sealed)
            }
        }
        lifecycleScope.launch {
            quinnAdapter.overCarrier.collect { carrier ->
                quinnStateProxy.updateOverCarrier(carrier)
            }
        }
        lifecycleScope.launch {
            quinnAdapter.lastAutoRecoveryAtMs.collect { at ->
                quinnStateProxy.updateLastAutoRecoveryAt(at)
            }
        }
        lifecycleScope.launch {
            quinnAdapter.failoverCount.collect { count ->
                quinnStateProxy.updateFailoverCount(count)
            }
        }
    }

    // The port-forward standing is polled for as long
    // as this service lives: while the app is on screen, which binds it,
    // and while a tunnel is up, which is the only time a forwarded port,
    // and so a strike, can exist. A strike then reaches the shade even
    // with the app in the background. A voucher a ban refused waits, sealed,
    // for that same poll to learn the ban ended. Nothing leaves before the
    // privacy disclosure is accepted.
    private fun launchAccountStanding() {
        val disclosureAccepted =
            getKoin().get<UserPreferencesRepository>().preferencesFlow().map {
                it.isPrivacyDisclosureAccepted
            }
        lifecycleScope.launch {
            getKoin().get<WarrenAccountStandingPoller>().runWhile(disclosureAccepted)
        }
        lifecycleScope.launch {
            getKoin().get<HeldVoucherRedeemer>().runWhile(disclosureAccepted)
        }
    }

    // A revocation from another device of the account is
    // acted on for as long as this service lives, the app on screen or a
    // tunnel up: the native side ends a running session on it, and the wake of
    // that transition is what brings the wallet's logout and the revoked
    // screen without a restart.
    private fun launchRevocationWatch() {
        val tunnelState = getKoin().get<WarrenTunnelStateProvider>()
        lifecycleScope.launch {
            getKoin().get<DeviceRevocationUseCase>().watch(tunnelState.connectedInfo)
        }
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        Logger.i(
            "onStartCommand (intent=$intent, action=${intent?.action}, flags=$flags, startId=$startId)",
        )

        val startResult = super.onStartCommand(intent, flags, startId)

        // Always promote to foreground if connect/disconnect actions are provided to mitigate cases
        // where the service would potentially otherwise be too slow running `startForeground`.
        when {
            intent.isFromSystem() || intent?.action == KEY_CONNECT_ACTION -> {
                // Boot auto-start (KEY_CONNECT_ACTION from the boot receiver or a
                // notification Connect button) and system always-on (isFromSystem)
                // both arrive without a config. Run the full connect orchestration,
                // which resolves the wallet + config, stages the mnemonic, and
                // dispatches KEY_WARREN_CONNECT_QUINN_ACTION back to this service.
                // The mnemonic read is silent (app-bound key), so this works
                // headless after boot even while the keyguard is locked.
                foregroundNotificationHandler.startForeground()
                lifecycleScope.launch {
                    val outcome = warrenConnectUseCase.invoke(applicationContext)
                    if (outcome !is WarrenConnectUseCase.Outcome.Success) {
                        Logger.w("auto-start/always-on connect did not dispatch: $outcome")
                    }
                }
            }

            intent?.action == KEY_RECONNECT_ACTION -> {
                // Reconnect reuses the cached mnemonic (no biometric re-prompt)
                // and does nothing if there is no active session. Rebuild the
                // config from the CURRENT settings so the reconnect applies
                // exit/entry/DAITA/NAT-PMP/DNS changes made since the last
                // connect; without this the adapter would reuse its stale cached
                // config and the new settings would be silently dropped. The
                // rebuild (relay catalogue + settings reads + exit-key check)
                // runs off the main thread to avoid an ANR on a slow device.
                foregroundNotificationHandler.startForeground()
                lifecycleScope.launch {
                    val config =
                        withContext(Dispatchers.IO) {
                            when (val result = warrenConnectUseCase.buildFreshConfig()) {
                                is WarrenConnectUseCase.ConfigResult.Ready -> result.config
                                else -> {
                                    Logger.w(
                                        "Reconnect: config rebuild unavailable ($result), " +
                                            "reusing the cached config",
                                    )
                                    null
                                }
                            }
                        }
                    if (config != null) {
                        quinnAdapter.reconnectWith(config)
                    } else {
                        quinnAdapter.reconnect()
                    }
                }
            }

            intent?.action == KEY_WARREN_CONNECT_QUINN_ACTION -> {
                // Dedicated Quinn connect path. The caller has already
                // retrieved the mnemonic via the UI-side
                // BiometricPromptAuthorizer, stashed it in MnemonicCache, and
                // serialised a WarrenTunnelConfig in the extras.
                foregroundNotificationHandler.startForeground()
                val configJson = intent.getStringExtra(KEY_WARREN_TUNNEL_CONFIG_JSON)
                val mnemonic = MnemonicCache.consume()
                when {
                    configJson == null -> {
                        Logger.e("$KEY_WARREN_CONNECT_QUINN_ACTION missing config JSON extra")
                    }
                    mnemonic == null -> {
                        Logger.e(
                            "$KEY_WARREN_CONNECT_QUINN_ACTION fired without a staged mnemonic " +
                                "(UI must call MnemonicCache.put() before startService)",
                        )
                    }
                    else -> {
                        val config =
                            try {
                                warrenTunnelConfigFromWireJson(configJson)
                            } catch (e: Exception) {
                                Logger.e(throwable = e) {
                                    "Failed to deserialise WarrenTunnelConfig"
                                }
                                null
                            }
                        if (config != null) {
                            lifecycleScope.launch {
                                recordTunnelRequested(true)
                                // Ownership of the mnemonic transfers to the
                                // adapter, which holds it as a zeroizable
                                // Mnemonic for the session's reconnect path and
                                // wipes it via close() on teardown.
                                quinnAdapter.connect(config, mnemonic)
                            }
                        } else {
                            // No connect launched -> close eagerly so
                            // the CharArray isn't held past the dispatch.
                            mnemonic.close()
                        }
                    }
                }
            }

            intent?.action == KEY_DISCONNECT_ACTION -> {
                // WarrenTileService might have launched this service with the expectancy of it
                // being foreground, thus it must go into foreground to please the android system
                // requirements.
                foregroundNotificationHandler.startForeground()
                // Disconnect always routes through the Quinn adapter
                // now. If no session is running, this is a no-op
                // (Mutex + state-machine guard inside the adapter).
                lifecycleScope.launch {
                    recordTunnelRequested(false)
                    quinnAdapter.disconnect()
                }

                // If disconnect intent is received and no one is using this service, simply stop
                // foreground and let system stop service when it deems it not to be necessary.
                // Locked apps keep it there: their blackhole comes up with the teardown.
                if (
                    bindCount.get() == 0 &&
                        getKoin().get<WarrenLocalSettingsRepository>().lockedApps.value.isEmpty()
                ) {
                    foregroundNotificationHandler.stopForeground()
                }
            }

            intent == null -> {
                // A start with no intent is the system bringing the service back after its
                // process died (a crash, a memory kill). Bring back the tunnel the user had
                // asked for, on the same terms as after an app update; otherwise the phone stays
                // on the bare network without a word.
                lifecycleScope.launch {
                    val prefs = getKoin().get<UserPreferencesRepository>().preferences()
                    val restore =
                        shouldRestoreTunnelAfterUpdate(
                            tunnelRequested = prefs.tunnelRequested,
                            alwaysOnVpn = prefs.alwaysOnVpn,
                            hasVpnPermission = prepareVpnSafe().isRight(),
                        )
                    Logger.i(
                        "Service restarted after its process died; restoring the tunnel: $restore",
                    )
                    if (restore) {
                        foregroundNotificationHandler.startForeground()
                        val outcome = warrenConnectUseCase.invoke(applicationContext)
                        if (outcome !is WarrenConnectUseCase.Outcome.Success) {
                            Logger.w("restart connect did not dispatch: $outcome")
                        }
                    }
                }
            }

            intent.action == KEY_HOLD_LOCKED_APPS_ACTION -> {
                // Sent at boot and when an app is locked with no tunnel up. The
                // foreground comes first, as for every action this service is
                // started with; the adapter leaves it if nothing is to be held.
                foregroundNotificationHandler.startForeground()
                lifecycleScope.launch {
                    quinnAdapter.holdLockedApps()
                    if (isIdle()) foregroundNotificationHandler.stopForeground()
                }
            }
        }

        return startResult
    }

    override fun onBind(intent: Intent?): IBinder {
        val count = bindCount.incrementAndGet()
        Logger.i("onBind: $intent, bindCount: $count")

        if (intent.isFromSystem()) {
            Logger.i("onBind was from system")
            foregroundNotificationHandler.startForeground()
        }

        // We always need to return a binder. If the system binds to our VPN service, VpnService
        // will return a binder that shall be user, otherwise we return an empty dummy binder to
        // keep connection service alive since the actual communication happens over gRPC.
        return super.onBind(intent) ?: emptyBinder()
    }

    override fun onRebind(intent: Intent?) {
        super.onRebind(intent)
        val count = bindCount.incrementAndGet()
        Logger.i("onRebind: $intent, bindCount: $count")

        if (intent.isFromSystem()) {
            Logger.i("onRebind from system")
            foregroundNotificationHandler.startForeground()
        }
    }

    private fun emptyBinder() =
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            Binder(this.toString())
        } else {
            Binder()
        }

    /**
     * What an update needs to know to bring the tunnel back; see
     * `TunnelRestoreAfterUpdateReceiver`.
     */
    private suspend fun recordTunnelRequested(requested: Boolean) =
        getKoin().get<UserPreferencesRepository>().setTunnelRequested(requested)

    /**
     * Read once the tunnel is up: while it is still being set up, even an always-on start answers
     * false.
     */
    private suspend fun recordAlwaysOnVpn() {
        val sdkQ = Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q
        val protection = (sdkQ && isAlwaysOn) to (sdkQ && isLockdownEnabled)
        if (protection != recordedProtection) {
            val (alwaysOnVpn, lockdown) = protection
            Logger.i("Tunnel connected (always-on VPN: $alwaysOnVpn, lockdown: $lockdown)")
            getKoin()
                .get<UserPreferencesRepository>()
                .recordSystemVpnProtection(alwaysOnVpn, lockdown, Instant.now())
            recordedProtection = protection
        }
    }

    override fun onRevoke() {
        Logger.d("onRevoke")
        // The system closes the interface as soon as this returns, so the
        // teardown has to complete here; the adapter runs it on its own
        // dispatcher and the wait is bounded so a wedged native close can
        // never hang the main thread past the ANR budget. A teardown the bound
        // cut short still runs, on the adapter's scope, once the lock frees.
        runBlocking(Dispatchers.IO) {
            // Another VPN took over, or the user revoked this one: nothing to
            // bring back after an update.
            withTimeoutOrNull(REVOKE_TEARDOWN_TIMEOUT_MS) { recordTunnelRequested(false) }
            // The VPN slot is another app's now: an interface established here
            // would take it back, so the locked apps are not held.
            if (
                !quinnAdapter.disconnectWithin(REVOKE_TEARDOWN_TIMEOUT_MS, holdLockedApps = false)
            ) {
                Logger.w(
                    "onRevoke: teardown still pending after $REVOKE_TEARDOWN_TIMEOUT_MS ms; " +
                        "it finishes in the background",
                )
            }
        }
    }

    override fun onUnbind(intent: Intent): Boolean {
        val count = bindCount.decrementAndGet()
        Logger.i("onUnbind: $intent, bindCount: $count")

        // Foreground?
        if (intent.isFromSystem()) {
            Logger.i("onUnbind from system")
            foregroundNotificationHandler.stopForeground()
        }

        return true
    }

    override fun onDestroy() {
        super.onDestroy()
        Logger.i("WarrenVpnService: onDestroy")

        connectivityMonitor.clearSocketProtector()
        unregisterReceiver(packagesChanged)
        physicalNetworks.stop()

        // `disconnect()` is idempotent (state-machine guards a no-op if
        // already disconnected), so it is safe even if no session was
        // ever started. Nothing here waits for it: the lifecycle scope is
        // already cancelled, and the adapter's own scope outlives the service.
        quinnAdapter.disconnectInBackground()

        Logger.i("Shutdown complete")
    }

    private fun registerPackagesChanged() {
        ContextCompat.registerReceiver(
            this,
            packagesChanged,
            IntentFilter().apply {
                addAction(Intent.ACTION_PACKAGE_ADDED)
                addAction(Intent.ACTION_PACKAGE_REMOVED)
                addDataScheme("package")
            },
            ContextCompat.RECEIVER_NOT_EXPORTED,
        )
    }

    /**
     * The blackhole of the locked apps: the foreground follows it, the UI reads it through the
     * proxy, and a service created for any reason (the UI binding it, a restart after the system
     * killed the process) holds the locked apps again, but only while this app is still the
     * prepared VPN app: an interface established after another app took the slot would take it
     * back.
     */
    private val followLockedApps: () -> Unit = {
        foregroundNotificationHandler.followLockGuard(lifecycleScope, quinnAdapter, isIdle)
        lifecycleScope.launch {
            quinnAdapter.lockGuardActive.collect(quinnStateProxy::updateLockGuardActive)
        }
        val locked = getKoin().get<WarrenLocalSettingsRepository>().lockedApps.value
        if (locked.isNotEmpty() && prepareVpnSafe().isRight()) {
            lifecycleScope.launch { quinnAdapter.holdLockedApps() }
        }
    }

    /**
     * Whether nothing needs the foreground: no tunnel interface of the tunnel's own, no blackhole
     * holding locked apps, and nobody bound to the service.
     */
    private val isIdle: () -> Boolean = {
        val state = quinnAdapter.state.value
        (state is WarrenTunnelState.Disconnected || state is WarrenTunnelState.Failed) &&
            !quinnAdapter.lockGuardActive.value &&
            bindCount.get() == 0
    }

    // If an intent is from the system it is because of the OS starting/stopping the VPN.
    private fun Intent?.isFromSystem(): Boolean {
        return this?.action == SERVICE_INTERFACE
    }

    companion object {
        /**
         * How long a system revoke may wait for the session teardown. The native close is a task
         * abort plus fd closes (tens of milliseconds); the bound only matters when something is
         * wedged.
         */
        private const val REVOKE_TEARDOWN_TIMEOUT_MS = 3_000L
    }
}
