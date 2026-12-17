package com.warrenbrowse.vpn.di

import android.content.Context
import android.content.pm.PackageManager
import androidx.core.app.NotificationManagerCompat
import androidx.datastore.core.DataStore
import androidx.datastore.dataStore
import co.touchlab.kermit.Logger
import com.warrenbrowse.vpn.BuildConfig
import com.warrenbrowse.vpn.app.announcements.WarrenAnnouncementPoller
import com.warrenbrowse.vpn.app.connect.HeldVoucherRedeemer
import com.warrenbrowse.vpn.app.connect.PurchaseVoucherKeeper
import com.warrenbrowse.vpn.app.connect.RelayCatalog
import com.warrenbrowse.vpn.app.connect.WarrenConnectUseCase
import com.warrenbrowse.vpn.app.connect.WarrenDisconnectUseCase
import com.warrenbrowse.vpn.app.connect.WarrenIncidentReportUseCase
import com.warrenbrowse.vpn.app.connect.WarrenJniPurchaseVoucherBridge
import com.warrenbrowse.vpn.app.connect.WarrenReconnectUseCase
import com.warrenbrowse.vpn.app.connect.WarrenSubscriptionUseCase
import com.warrenbrowse.vpn.app.connect.WarrenTunnelConfigBuilder
import com.warrenbrowse.vpn.app.connectivity.WarrenConnectivityMonitor
import com.warrenbrowse.vpn.app.forum.AndroidForumPlatformReads
import com.warrenbrowse.vpn.app.forum.ForumAttachController
import com.warrenbrowse.vpn.app.forum.ForumDiagnostics
import com.warrenbrowse.vpn.app.forum.ForumDigestPoller
import com.warrenbrowse.vpn.app.forum.ForumEventsJournal
import com.warrenbrowse.vpn.app.forum.ForumJournal
import com.warrenbrowse.vpn.app.forum.ForumLoginController
import com.warrenbrowse.vpn.app.forum.WarrenForumActivityUseCase
import com.warrenbrowse.vpn.app.forum.WarrenForumAttachUseCase
import com.warrenbrowse.vpn.app.forum.WarrenForumCodeUseCase
import com.warrenbrowse.vpn.app.forum.WarrenForumLoginUseCase
import com.warrenbrowse.vpn.app.forum.WarrenSupportReporterImpl
import com.warrenbrowse.vpn.app.network.WarrenNetworkInfoUseCase
import com.warrenbrowse.vpn.app.notices.WarrenNoticePoller
import com.warrenbrowse.vpn.app.product.thisBuildProductFlags
import com.warrenbrowse.vpn.app.service.WarrenQuinnStateProxy
import com.warrenbrowse.vpn.app.standing.WarrenAccountStandingPoller
import com.warrenbrowse.vpn.feature.language.impl.LanguageRepository
import com.warrenbrowse.vpn.jni.WarrenJniBridgeImpl
import com.warrenbrowse.vpn.lib.common.util.AppDispatchers
import com.warrenbrowse.vpn.lib.common.util.processScope
import com.warrenbrowse.vpn.lib.model.BuildVersion
import com.warrenbrowse.vpn.lib.model.NotificationChannel
import com.warrenbrowse.vpn.lib.model.STRIKE_DISMISSAL_PREFIX
import com.warrenbrowse.vpn.lib.pushnotification.NotificationChannelFactory
import com.warrenbrowse.vpn.lib.pushnotification.NotificationManager
import com.warrenbrowse.vpn.lib.pushnotification.NotificationProvider
import com.warrenbrowse.vpn.lib.pushnotification.forum.ForumActivityNotificationProvider
import com.warrenbrowse.vpn.lib.pushnotification.standing.AccountStrikeNotificationProvider
import com.warrenbrowse.vpn.lib.pushnotification.tunnelstate.TunnelStateNotificationProvider
import com.warrenbrowse.vpn.lib.repository.AccountStrikeAlerts
import com.warrenbrowse.vpn.lib.repository.AndroidKeystoreBlobSealer
import com.warrenbrowse.vpn.lib.repository.AndroidKeystoreWalletRepository
import com.warrenbrowse.vpn.lib.repository.BetaAccessGrantState
import com.warrenbrowse.vpn.lib.repository.BetaAccessOnCreateWalletRepository
import com.warrenbrowse.vpn.lib.repository.ConnectionProxy
import com.warrenbrowse.vpn.lib.repository.DeviceRepository
import com.warrenbrowse.vpn.lib.repository.ForumActivityAlerts
import com.warrenbrowse.vpn.lib.repository.ForumActivityOpenRequests
import com.warrenbrowse.vpn.lib.repository.ForumActivityRepository
import com.warrenbrowse.vpn.lib.repository.ForumActivityState
import com.warrenbrowse.vpn.lib.repository.ForumIdentityRepository
import com.warrenbrowse.vpn.lib.repository.ForumIdentityWalletBinding
import com.warrenbrowse.vpn.lib.repository.ForumNotificationsReader
import com.warrenbrowse.vpn.lib.repository.ForumPreflight
import com.warrenbrowse.vpn.lib.repository.ForumSignInRequests
import com.warrenbrowse.vpn.lib.repository.LocaleRepository
import com.warrenbrowse.vpn.lib.repository.PendingVoucherStore
import com.warrenbrowse.vpn.lib.repository.SealedPendingVoucherStore
import com.warrenbrowse.vpn.lib.repository.SharedPreferencesBlobShelf
import com.warrenbrowse.vpn.lib.repository.SharedPreferencesForumIdentityRepository
import com.warrenbrowse.vpn.lib.repository.UserPreferencesMigration
import com.warrenbrowse.vpn.lib.repository.UserPreferencesRepository
import com.warrenbrowse.vpn.lib.repository.UserPreferencesSerializer
import com.warrenbrowse.vpn.lib.repository.WalletRepository
import com.warrenbrowse.vpn.lib.repository.WarrenAccountDeletionBridge
import com.warrenbrowse.vpn.lib.repository.WarrenAccountStandingRepository
import com.warrenbrowse.vpn.lib.repository.WarrenAccountStandingState
import com.warrenbrowse.vpn.lib.repository.WarrenAnnouncementRepository
import com.warrenbrowse.vpn.lib.repository.WarrenAnnouncementState
import com.warrenbrowse.vpn.lib.repository.WarrenAppRoutesStatusProvider
import com.warrenbrowse.vpn.lib.repository.WarrenAutoRecoveryProvider
import com.warrenbrowse.vpn.lib.repository.WarrenDeviceBridge
import com.warrenbrowse.vpn.lib.repository.WarrenFailoverProvider
import com.warrenbrowse.vpn.lib.repository.WarrenHostOfflineProvider
import com.warrenbrowse.vpn.lib.repository.WarrenIncidentReporter
import com.warrenbrowse.vpn.lib.repository.WarrenJniBridge
import com.warrenbrowse.vpn.lib.repository.WarrenLocalSettingsRepository
import com.warrenbrowse.vpn.lib.repository.WarrenLockGuardProvider
import com.warrenbrowse.vpn.lib.repository.WarrenNatPmpStatusProvider
import com.warrenbrowse.vpn.lib.repository.WarrenNetworkInfoProvider
import com.warrenbrowse.vpn.lib.repository.WarrenNetworkStatsProvider
import com.warrenbrowse.vpn.lib.repository.WarrenNetworkStatsRepository
import com.warrenbrowse.vpn.lib.repository.WarrenNoticeRepository
import com.warrenbrowse.vpn.lib.repository.WarrenNoticeState
import com.warrenbrowse.vpn.lib.repository.WarrenPathHealthProvider
import com.warrenbrowse.vpn.lib.repository.WarrenPathMetricsProvider
import com.warrenbrowse.vpn.lib.repository.WarrenPinFallbackProvider
import com.warrenbrowse.vpn.lib.repository.WarrenProductFlags
import com.warrenbrowse.vpn.lib.repository.WarrenQuinnConnectInvoker
import com.warrenbrowse.vpn.lib.repository.WarrenQuinnDisconnectInvoker
import com.warrenbrowse.vpn.lib.repository.WarrenQuinnReconnectInvoker
import com.warrenbrowse.vpn.lib.repository.WarrenRelayProvider
import com.warrenbrowse.vpn.lib.repository.WarrenStandingBridge
import com.warrenbrowse.vpn.lib.repository.WarrenSubscriptionInvoker
import com.warrenbrowse.vpn.lib.repository.WarrenSupportReporter
import com.warrenbrowse.vpn.lib.repository.WarrenTunnelStateProvider
import com.warrenbrowse.vpn.lib.usecase.DeviceRevocationUseCase
import com.warrenbrowse.vpn.lib.usecase.WarrenDeleteAccountUseCase
import com.warrenbrowse.vpn.lib.usecase.WarrenLogoutUseCase
import com.warrenbrowse.vpn.repository.UserPreferences
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.flow.map
import org.koin.android.ext.koin.androidContext
import org.koin.core.module.dsl.createdAtStart
import org.koin.core.module.dsl.withOptions
import org.koin.dsl.bind
import org.koin.dsl.binds
import org.koin.dsl.module

val appModule = module {
    single { AppDispatchers.Standard }
    single { ApplicationScope.createDoNotCallUseDiInstead(get()) }

    single { androidContext().resources }
    single { androidContext().userPreferencesStore }
    single { BuildVersion(BuildConfig.VERSION_NAME, BuildConfig.VERSION_CODE) }
    single { DeviceRepository(bridge = get(), wallet = get()) }
    // Here rather than in uiModule: the VPN service watches for this device's
    // revocation, and Android starts it without the activity (after an update
    // while connected, at boot under always-on), when uiModule is not loaded.
    single { WarrenLogoutUseCase(tunnelState = get(), disconnect = get(), wallet = get()) }
    single {
        val logOut = get<WarrenLogoutUseCase>()
        DeviceRevocationUseCase(devices = get(), wallet = get(), logOut = { logOut() })
    }
    single {
        val logOut = get<WarrenLogoutUseCase>()
        WarrenDeleteAccountUseCase(bridge = get(), wallet = get(), logOut = { logOut() })
    }
    single { UserPreferencesRepository(get(), get()) }
    // ConnectionProxy reads live tunnel state from WarrenTunnelStateProvider.
    single { ConnectionProxy(tunnelStateProvider = get()) }

    // lib/repository consumes the JNI surface via
    // this interface (lives in lib/repository). The concrete impl
    // lives in `:app/jni/WarrenJniBridgeImpl` so the `lib/<x>` modules
    // never reach into `:app`.
    single { WarrenJniBridgeImpl() } binds
        arrayOf(
            WarrenJniBridge::class,
            WarrenStandingBridge::class,
            WarrenDeviceBridge::class,
            WarrenAccountDeletionBridge::class,
        )

    // Resolved lazily: the subscription use case signs through this very
    // repository, so it cannot be a constructor dependency of it.
    single {
        BetaAccessOnCreateWalletRepository(
            delegate = AndroidKeystoreWalletRepository(context = androidContext(), jni = get()),
            productFlags = get(),
            subscriptions = { get<WarrenSubscriptionInvoker>() },
            scope = get<ApplicationScope>(),
        )
    } binds arrayOf(WalletRepository::class, BetaAccessGrantState::class)

    // Warren-side tunnel toggles (DAITA / NAT-PMP / multi-hop), kept
    // separate from the proto-backed UserPreferencesRepository.
    single { WarrenLocalSettingsRepository(androidContext()) }

    // Relay catalogue via WarrenJni.listRelays.
    single { RelayCatalog() } bind WarrenRelayProvider::class

    // Process-singleton mirror of WarrenQuinnAdapter.state so Composables can
    // read tunnel transitions without binding the service.
    single { WarrenQuinnStateProxy() } binds
        arrayOf(
            WarrenTunnelStateProvider::class,
            WarrenNatPmpStatusProvider::class,
            WarrenAutoRecoveryProvider::class,
            WarrenPathHealthProvider::class,
            WarrenFailoverProvider::class,
            WarrenPathMetricsProvider::class,
            WarrenAppRoutesStatusProvider::class,
            WarrenLockGuardProvider::class,
            WarrenPinFallbackProvider::class,
        )

    // Process-wide truthful connectivity source: feeds the adapter's
    // connect/retry gating and the UI host-offline honesty surfaces.
    // The scope must not be the main one: resolving the status opens and
    // connects UDP sockets to probe each IP family, which blocks the caller.
    single {
        WarrenConnectivityMonitor(
            connectivityManager =
                androidContext().getSystemService(Context.CONNECTIVITY_SERVICE)
                    as android.net.ConnectivityManager,
            scope =
                CoroutineScope(get<ApplicationScope>().coroutineContext + get<AppDispatchers>().io),
        )
    } bind WarrenHostOfflineProvider::class

    // Orchestrates biometric unlock + config build + service dispatch for the
    // Warren Quinn connect.
    single {
        WarrenTunnelConfigBuilder(localSettings = get(), productFlags = get(), relayCatalog = get())
    }
    single {
        WarrenConnectUseCase(
            appContext = androidContext(),
            walletRepository = get(),
            configBuilder = get(),
            localSettings = get(),
            connectionProxy = get(),
        )
    } bind WarrenQuinnConnectInvoker::class

    // Disconnect path bound to the lib-side surface contract; Connect button +
    // tile service + notification action all resolve this single binding.
    single { WarrenDisconnectUseCase(context = androidContext(), connectionProxy = get()) } bind
        WarrenQuinnDisconnectInvoker::class

    single { WarrenReconnectUseCase(context = androidContext(), connectionProxy = get()) } bind
        WarrenQuinnReconnectInvoker::class

    // The user-driven incident report behind the key-mismatch dialog's
    // "Report to Warren"; the automatic exit-down report needs no binding,
    // the tunnel adapter posts it through its own platform seam.
    single { WarrenIncidentReportUseCase(walletRepository = get(), jni = get()) } bind
        WarrenIncidentReporter::class

    // Subscription-status fetch: biometric unlock + signed GET /v1/subscription.
    // A pulled purchase voucher is sealed with a Keystore key before its redemption, so a
    // restart during a ban that refuses it cannot lose a paid secret.
    single<PendingVoucherStore> {
        SealedPendingVoucherStore(
            AndroidKeystoreBlobSealer(),
            SharedPreferencesBlobShelf(androidContext()),
        )
    }
    single { PurchaseVoucherKeeper(WarrenJniPurchaseVoucherBridge, get()) }
    single {
        WarrenSubscriptionUseCase(
            walletRepository = get(),
            localSettings = get(),
            standing = get(),
            purchases = get(),
            pollScope = get<ApplicationScope>(),
        )
    } bind WarrenSubscriptionInvoker::class
    single {
        val subscriptions = get<WarrenSubscriptionUseCase>()
        HeldVoucherRedeemer(standing = get(), wallet = get()) { subscriptions.redeemHeldVouchers() }
    }

    // Community-forum wallet login: the deep-link consent controller and
    // the sign + POST use case. `WarrenJni.forumLogin` signs AND sends in Rust.
    single { ForumLoginController(scope = get<ApplicationScope>()) }
    single<ForumIdentityRepository> { SharedPreferencesForumIdentityRepository(androidContext()) }
    // Erasing the wallet erases the forum name learnt under it. Resolved by
    // the application's IO warm-up rather than at Koin start: both
    // repositories it needs read their preferences at construction, and Koin
    // start runs on the main thread.
    single {
        ForumIdentityWalletBinding(
                wallet = get(),
                forumIdentity = get(),
                scope = get<ApplicationScope>(),
            )
            .also { it.start() }
    }
    single<ForumJournal> {
        ForumEventsJournal(
            logDir = androidContext().filesDir.resolve(KERMIT_FILE_LOG_DIR_NAME),
            scope = get<ApplicationScope>(),
        )
    }
    single {
        WarrenForumLoginUseCase(
            walletRepository = get(),
            forumIdentityRepository = get(),
            journal = get(),
            jni = get(),
            tunnelState = get(),
        )
    }
    // The forum's "attach your logs" page: the deep-link consent
    // controller and the collect + gzip + sign + POST use case.
    single { ForumAttachController(scope = get<ApplicationScope>()) }
    single {
        WarrenForumAttachUseCase(
            walletRepository = get(),
            reporter = get(),
            journal = get(),
            jni = get(),
            tunnelState = get(),
        )
    }
    // The sign-in code typed by hand is placed by the broker's status reads
    // first: a login session raises the login consent, an attach session the
    // attach consent.
    single<ForumSignInRequests> {
        WarrenForumCodeUseCase(
            jni = get(),
            loginController = get(),
            attachController = get(),
            journal = get(),
        )
    }
    // The forum activity badge: one number for the bell, the
    // notification and the panel, from the broadcast digest indexed by the
    // wallet's slot, corrected by what the panel itself proved. The alerts
    // surface is the notification provider registered below.
    single {
        ForumActivityRepository(
                identity = get<ForumIdentityRepository>().identity,
                enabled = get<WarrenLocalSettingsRepository>().forumNotificationsEnabled,
                alerts = get(),
                scope = get<ApplicationScope>(),
            )
            .also { it.start() }
    } bind ForumActivityState::class
    single<ForumNotificationsReader> {
        WarrenForumActivityUseCase(
            walletRepository = get(),
            forumIdentityRepository = get(),
            activity = get(),
            jni = get(),
            tunnelState = get(),
        )
    }
    single { ForumDigestPoller(jni = get(), activity = get(), tunnelState = get()) }
    // The operator broadcast banner: one signed message from the
    // operator, verified in Rust and shown above every other banner. The state
    // is in memory only, so an erased notice can never come back off a disk
    // cache.
    single { WarrenNoticeRepository() } bind WarrenNoticeState::class
    single {
        WarrenNoticePoller(
            jni = get(),
            state = get(),
            tunnelState = get(),
            clientVersion = BuildConfig.VERSION_NAME,
        )
    }
    // The launch announcement card: a signed broadcast document, plus the
    // wallet-signed lookup of the code this account was pre-assigned. The state
    // is in memory only, so a withdrawn card cannot come back off a disk cache
    // and no code outlives the campaign on disk; only the reader's dismissal is
    // persisted, in the user preferences.
    single { WarrenAnnouncementRepository() } bind WarrenAnnouncementState::class
    single {
        WarrenAnnouncementPoller(
            jni = get(),
            state = get(),
            tunnelState = get(),
            wallet = get(),
            clientVersion = BuildConfig.VERSION_NAME,
            isPlayBuild = get<WarrenProductFlags>().isPlayBuild,
        )
    }
    single { ForumActivityOpenRequests() }
    // The wallet's port-forward abuse standing: in
    // memory only, re-read on every service start; which strikes were already
    // announced is Rust's to remember, as digests.
    single { WarrenAccountStandingRepository() } bind WarrenAccountStandingState::class
    single {
        WarrenAccountStandingPoller(
            jni = get(),
            state = get(),
            alerts = get(),
            wallet = get(),
            forgetDismissedStrikes = {
                get<UserPreferencesRepository>().forgetDismissedNotices(STRIKE_DISMISSAL_PREFIX)
            },
        )
    }
    single<WarrenSupportReporter> {
        WarrenSupportReporterImpl(
            context = androidContext(),
            jni = get(),
            walletRepository = get(),
            forumIdentityRepository = get(),
            tunnelState = get(),
            journal = get(),
            appLogDir = androidContext().filesDir.resolve(KERMIT_FILE_LOG_DIR_NAME),
            facts = ForumDiagnostics(AndroidForumPlatformReads(androidContext(), get())),
        )
    }

    single { LocaleRepository(get()) }
    single { LanguageRepository(androidContext()) }
    single<PackageManager> { androidContext().packageManager }

    single { NotificationChannel.TunnelUpdates } bind NotificationChannel::class
    single { NotificationChannel.ForumActivity } bind NotificationChannel::class
    single { NotificationChannel.AccountStanding } bind NotificationChannel::class
    single { NotificationChannelFactory(get(), get(), getAll()) } withOptions { createdAtStart() }
    single { NotificationManagerCompat.from(androidContext()) }
    single { NotificationManager(get(), getAll(), get(), get<ApplicationScope>()) } withOptions
        {
            createdAtStart()
        }
    single {
        TunnelStateNotificationProvider(
            androidContext(),
            get(),
            get(),
            get(),
            get<NotificationChannel.TunnelUpdates>().id,
            get<ApplicationScope>(),
            lockedApps =
                get<WarrenLocalSettingsRepository>().lockedApps.map { apps ->
                    val packageManager = androidContext().packageManager
                    apps.count { app ->
                        try {
                            packageManager.getApplicationInfo(app, 0)
                            true
                        } catch (_: PackageManager.NameNotFoundException) {
                            false
                        }
                    }
                },
            lockGuardActive = get<WarrenQuinnStateProxy>().lockGuardActive,
        )
    } bind NotificationProvider::class
    single { ForumActivityNotificationProvider(get<NotificationChannel.ForumActivity>().id) } binds
        arrayOf(NotificationProvider::class, ForumActivityAlerts::class)
    single {
        AccountStrikeNotificationProvider(get<NotificationChannel.AccountStanding>().id)
    } binds arrayOf(NotificationProvider::class, AccountStrikeAlerts::class)
    // Compile-time product facts for lib modules (they cannot read the
    // app BuildConfig): the beta flavor drives the BETA banner and the
    // payment-surface masking, the store flavor closes every purchase entry.
    single<WarrenProductFlags> { thisBuildProductFlags() }

    // Public /v1/network descriptor feed (display data: the beta banner
    // reads the live bandwidth cap from it).
    single { WarrenNetworkInfoUseCase(bridge = get(), scope = get<ApplicationScope>()) } bind
        WarrenNetworkInfoProvider::class

    // Public /v1/network/stats feed. It polls only while a surface collects it, so nothing starts
    // it from the activity the way the notices are.
    single {
        val tunnelState = get<WarrenTunnelStateProvider>()
        WarrenNetworkStatsRepository(
            bridge = get(),
            scope = get<ApplicationScope>(),
            deferred = {
                ForumPreflight.of(tunnelState.connectedInfo.value) is ForumPreflight.Defer
            },
        )
    } bind WarrenNetworkStatsProvider::class
}

private val Context.userPreferencesStore: DataStore<UserPreferences> by
    dataStore(
        fileName = APP_PREFERENCES_NAME,
        serializer = UserPreferencesSerializer,
        produceMigrations = { UserPreferencesMigration.migrations(it, APP_PREFERENCES_NAME) },
    )

class ApplicationScope private constructor(private val cs: CoroutineScope) : CoroutineScope by cs {
    companion object {
        fun createDoNotCallUseDiInstead(dispatchers: AppDispatchers): ApplicationScope =
            ApplicationScope(
                processScope(dispatchers.main) { throwable ->
                    Logger.e(throwable) { "Uncaught exception in an application-scoped job" }
                },
            )
    }
}
