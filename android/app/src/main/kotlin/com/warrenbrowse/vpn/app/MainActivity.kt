package com.warrenbrowse.vpn.app

import android.content.Intent
import android.graphics.Color
import android.os.Build
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.SystemBarStyle
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.appcompat.app.AppCompatActivity
import androidx.compose.runtime.getValue
import androidx.compose.ui.platform.LocalConfiguration
import androidx.core.net.toUri
import androidx.core.splashscreen.SplashScreen.Companion.installSplashScreen
import androidx.core.util.Consumer
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.lifecycleScope
import androidx.lifecycle.repeatOnLifecycle
import androidx.metrics.performance.JankStats
import arrow.core.merge
import co.touchlab.kermit.Logger
import com.warrenbrowse.vpn.app.announcements.WarrenAnnouncementPoller
import com.warrenbrowse.vpn.app.design.surfaces
import com.warrenbrowse.vpn.app.design.systemColorTheme
import com.warrenbrowse.vpn.app.forum.ATTACH_LOGS_ACTION
import com.warrenbrowse.vpn.app.forum.ForumAttachController
import com.warrenbrowse.vpn.app.forum.ForumAttachPromptHost
import com.warrenbrowse.vpn.app.forum.ForumAttachVerdict
import com.warrenbrowse.vpn.app.forum.ForumDigestPoller
import com.warrenbrowse.vpn.app.forum.ForumEvent
import com.warrenbrowse.vpn.app.forum.ForumJournal
import com.warrenbrowse.vpn.app.forum.ForumLinkKind
import com.warrenbrowse.vpn.app.forum.ForumLinkVerdict
import com.warrenbrowse.vpn.app.forum.ForumLoginController
import com.warrenbrowse.vpn.app.forum.ForumLoginPromptHost
import com.warrenbrowse.vpn.app.forum.JournalField
import com.warrenbrowse.vpn.app.forum.LinkSource
import com.warrenbrowse.vpn.app.forum.classifyForumAttachLink
import com.warrenbrowse.vpn.app.forum.classifyForumLoginLink
import com.warrenbrowse.vpn.app.forum.forumDeepLinkAction
import com.warrenbrowse.vpn.app.forum.forumDigestWanted
import com.warrenbrowse.vpn.app.notices.WarrenNoticePoller
import com.warrenbrowse.vpn.app.perf.JankLogger
import com.warrenbrowse.vpn.app.perf.logJankToLogcat
import com.warrenbrowse.vpn.common.compose.finishDueClipboardWipe
import com.warrenbrowse.vpn.di.uiModule
import com.warrenbrowse.vpn.lib.common.constant.InternalIntentToken
import com.warrenbrowse.vpn.lib.common.constant.KEY_OPEN_FORUM_ACTIVITY
import com.warrenbrowse.vpn.lib.common.constant.KEY_REQUEST_VPN_PROFILE
import com.warrenbrowse.vpn.lib.common.util.CreateVpnProfile
import com.warrenbrowse.vpn.lib.common.util.appendHideNavOnPlayBuild
import com.warrenbrowse.vpn.lib.common.util.prepareVpnSafe
import com.warrenbrowse.vpn.lib.common.util.runCatchingCancellable
import com.warrenbrowse.vpn.lib.model.PrepareError
import com.warrenbrowse.vpn.lib.model.Prepared
import com.warrenbrowse.vpn.lib.repository.ForumActivityOpenRequests
import com.warrenbrowse.vpn.lib.repository.ForumIdentityRepository
import com.warrenbrowse.vpn.lib.repository.SplashCompleteRepository
import com.warrenbrowse.vpn.lib.repository.UserPreferencesRepository
import com.warrenbrowse.vpn.lib.repository.WarrenLocalSettingsRepository
import com.warrenbrowse.vpn.lib.repository.WarrenProductFlags
import com.warrenbrowse.vpn.lib.repository.WarrenQuinnConnectInvoker
import com.warrenbrowse.vpn.lib.ui.theme.AppTheme
import com.warrenbrowse.vpn.lib.usecase.inappnotification.EnvStandDownUseCase
import com.warrenbrowse.vpn.serviceconnection.ServiceConnectionManager
import com.warrenbrowse.vpn.serviceconnection.ServiceConnectionState
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.channels.awaitClose
import kotlinx.coroutines.flow.callbackFlow
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.launch
import org.koin.android.ext.android.getKoin
import org.koin.android.ext.android.inject
import org.koin.android.scope.AndroidScopeComponent
import org.koin.androidx.scope.activityScope
import org.koin.core.context.loadKoinModules

// `AppCompatActivity` rather than `ComponentActivity`: two things need more
// than the bare activity. `BiometricPrompt` (used by `BiometricPromptAuthorizer`
// for wallet unlock) requires a FragmentActivity host, and the per-app language
// picker needs AppCompat's delegate to apply a chosen locale below API 33,
// where the framework `LocaleManager` does not exist. AppCompatActivity extends
// FragmentActivity extends ComponentActivity, so every existing Compose,
// splash-screen and edge-to-edge path is unchanged; the post-splash theme is
// already an AppCompat theme (`AppTheme`, styles.xml).
class MainActivity : AppCompatActivity(), AndroidScopeComponent {
    override val scope by activityScope()

    private val launchVpnPermission =
        registerForActivityResult(CreateVpnProfile()) { _ -> dispatchWarrenConnect() }

    private val userPreferencesRepository by inject<UserPreferencesRepository>()
    private val serviceConnectionManager by inject<ServiceConnectionManager>()
    private val splashCompleteRepository by inject<SplashCompleteRepository>()
    private val warrenConnect by inject<WarrenQuinnConnectInvoker>()
    private val forumLoginController by inject<ForumLoginController>()
    private val forumAttachController by inject<ForumAttachController>()
    private val forumEventsJournal by inject<ForumJournal>()
    private val forumDigestPoller by inject<ForumDigestPoller>()
    private val noticePoller by inject<WarrenNoticePoller>()
    private val announcementPoller by inject<WarrenAnnouncementPoller>()
    private val forumActivityOpenRequests by inject<ForumActivityOpenRequests>()
    private val localSettings by inject<WarrenLocalSettingsRepository>()
    private val forumIdentityRepository by inject<ForumIdentityRepository>()
    private val productFlags by inject<WarrenProductFlags>()

    private fun dispatchWarrenConnect() {
        // Route the post-VPN-profile-grant connect (and the already-prepared
        // `Prepared` branch in handleRequestVpnProfileIntent) through the
        // Warren Quinn use-case.
        lifecycleScope.launch {
            runCatchingCancellable { warrenConnect.connect() }
                .onFailure { e -> Logger.e(throwable = e) { "Warren connect dispatch failed" } }
        }
    }

    private var isReadyNextDraw: Boolean = false

    // Frame deadline accounting for the whole window, folded into one logcat
    // line per janky second (`adb logcat -s WarrenJank`). On device only, in
    // every build: Warren keeps no telemetry, and a release build is the one
    // whose frames are worth reading. Held so it lives as long as the window.
    private var jankStats: JankStats? = null

    override fun onCreate(savedInstanceState: Bundle?) {
        loadKoinModules(listOf(uiModule))

        // Coexistence: a higher-priority product environment installed on
        // this device stands this build down, once, on the transition. Off
        // the main thread, because the package lookup is a binder call and
        // the settings it may rewrite are on disk. Here rather than in the
        // Application, because the teardown dispatches a foreground service
        // and the OS only accepts that from a foregrounded app.
        val envStandDown = getKoin().get<EnvStandDownUseCase>()
        lifecycleScope.launch(Dispatchers.IO) { envStandDown.refresh() }

        installSplashScreen().setKeepOnScreenCondition {
            val isReady = isReadyNextDraw
            isReadyNextDraw = splashCompleteRepository.isSplashComplete()
            !isReady
        }

        enableEdgeToEdge(
            statusBarStyle = SystemBarStyle.dark(Color.TRANSPARENT),
            navigationBarStyle = SystemBarStyle.dark(Color.TRANSPARENT),
        )

        super.onCreate(savedInstanceState)

        setContent {
            // Only the connect screen's surfaces follow the resolved theme;
            // the rest of the app has no light design yet and stays dark.
            val themePreference by localSettings.themePreference.collectAsStateWithLifecycle()
            val uiMode = LocalConfiguration.current.uiMode
            AppTheme(surfaces = themePreference.resolve(systemColorTheme(uiMode)).surfaces()) {
                WarrenApp(serviceConnectionManager)
                // Overlays: the forum-login and the attach-logs consent
                // prompts, shown when a `warren://forum-login` or a
                // `warren://attach-logs` deep link has been captured below.
                ForumLoginPromptHost()
                ForumAttachPromptHost()
            }
        }
        // A recovery phrase copied before the user left the app is wiped when the
        // window gets focus back, if its minute ran out meanwhile: focus is what
        // makes the clip readable again.
        window.decorView.viewTreeObserver.addOnWindowFocusChangeListener { hasFocus ->
            if (hasFocus) finishDueClipboardWipe(this)
        }
        val jankLogger = JankLogger()
        jankStats =
            JankStats.createAndTrack(window) { frame ->
                val endNanos = frame.frameStartNanos + frame.frameDurationUiNanos
                jankLogger
                    .onFrame(endNanos, frame.frameDurationUiNanos, frame.isJank)
                    ?.let(::logJankToLogcat)
            }

        // This is to protect against tapjacking attacks
        // This is applied at an OS level since Android 12 so it is only required on older versions
        // of Android
        // See https://developer.android.com/privacy-and-security/risks/tapjacking for more
        // information
        if (Build.VERSION.SDK_INT <= Build.VERSION_CODES.R) {
            window.decorView.rootView.filterTouchesWhenObscured = true
        }

        // Needs to be before we start the service, since we need to access the intent there
        lifecycleScope.launch { intents().collect(::handleIntent) }

        // We use lifecycleScope here to get less start service in background exceptions
        // Se this article for more information:
        // https://medium.com/@lepicekmichal/android-background-service-without-hiccup-501e4479110f
        lifecycleScope.launch {
            repeatOnLifecycle(Lifecycle.State.STARTED) {
                if (userPreferencesRepository.preferences().isPrivacyDisclosureAccepted) {
                    bindService()
                }
            }
        }

        // The operator notice poll lives exactly as long as the window is
        // visible and the privacy disclosure is accepted: a fetch on every
        // start (what the operator published while the app was away), then one
        // every five minutes, cancelled at stop. Nothing polls in the
        // background: the desktop daemon can, because it is already talking to
        // the API on its own channel, but an app that woke up for a banner
        // nobody is looking at would be a periodic beacon.
        lifecycleScope.launch {
            repeatOnLifecycle(Lifecycle.State.STARTED) {
                noticePoller.runWhile(
                    userPreferencesRepository.preferencesFlow().map {
                        it.isPrivacyDisclosureAccepted
                    },
                )
            }
        }

        // The announcement poll runs on the same terms as the notice one, and
        // for the same reason: a card nobody is looking at is not worth waking
        // the app for. The code an offer carries is drawn only when an
        // announcement actually carries one, so an ordinary poll stays a fetch
        // of a document identical for every client.
        lifecycleScope.launch {
            repeatOnLifecycle(Lifecycle.State.STARTED) {
                announcementPoller.runWhile(
                    userPreferencesRepository.preferencesFlow().map {
                        it.isPrivacyDisclosureAccepted
                    },
                )
            }
        }

        // The forum digest poll lives exactly as long as the window is visible
        // and the digest has a reader (`forumDigestWanted`): a fetch on every
        // start (what the app missed while away), then one a minute, cancelled
        // at stop. Nothing polls in the background, so the badge never turns
        // the app into a periodic presence signal.
        lifecycleScope.launch {
            repeatOnLifecycle(Lifecycle.State.STARTED) {
                forumDigestPoller.runWhile(
                    forumDigestWanted(
                        userPreferencesRepository.preferencesFlow().map {
                            it.isPrivacyDisclosureAccepted
                        },
                        localSettings.forumNotificationsEnabled,
                        forumIdentityRepository.identity,
                    ),
                )
            }
        }
    }

    override fun onRestoreInstanceState(savedInstanceState: Bundle) {
        super.onRestoreInstanceState(savedInstanceState)
        // Splash dismissal is unconditional: the splash decision tree in
        // `SplashViewModel` already routes the user to the right destination
        // before the splash completes.
        lifecycleScope.launch { splashCompleteRepository.onSplashCompleted() }
    }

    fun bindService() {
        serviceConnectionManager.bind()
    }

    override fun onStop() {
        super.onStop()
        if (serviceConnectionManager.connectionState.value == ServiceConnectionState.Bound) {
            serviceConnectionManager.unbind()
        }
    }

    override fun onDestroy() {
        jankStats?.isTrackingEnabled = false
        jankStats = null
        super.onDestroy()
    }

    // Every link a screen opens starts here, from a dialog too: Compose gives
    // each dialog window its own LocalUriHandler, so a handler provided at the
    // root of the content would miss the links opened from one.
    override fun startActivity(intent: Intent, options: Bundle?) {
        val link = intent.dataString?.takeIf { intent.action == Intent.ACTION_VIEW }
        val opened = link?.appendHideNavOnPlayBuild(productFlags.isPlayBuild)
        val started =
            if (opened != null && opened != link) {
                Intent(intent).setDataAndType(opened.toUri(), intent.type)
            } else {
                intent
            }
        super.startActivity(started, options)
    }

    private fun handleIntent(intent: Intent) {
        when (val action = intent.action) {
            // The activity is exported, so any app may send this action: only
            // the notification this process built carries the secret, and
            // without it the action would connect the VPN on another app's say.
            KEY_REQUEST_VPN_PROFILE -> {
                val secret = intent.getStringExtra(InternalIntentToken.EXTRA)
                if (InternalIntentToken.isGenuine(secret)) {
                    handleRequestVpnProfileIntent()
                } else {
                    Logger.w("Ignoring a VPN profile request this app did not send")
                }
            }
            // The forum notification was tapped: the panel opens once the main
            // flow is on screen (the navigator may not exist yet on a cold start).
            KEY_OPEN_FORUM_ACTIVITY -> forumActivityOpenRequests.request()
            Intent.ACTION_VIEW -> handleForumDeepLink(intent)
            else -> Logger.w("Unhandled intent action: $action")
        }
    }

    /**
     * A forum deep link: validate + stash it; the consent prompt (never a silent sign-in or a
     * silent upload) reads it and signs on approval. One intent filter serves both flows, so the
     * action picks the parser first. A rejected link is logged by class (scheme, action, sid shape,
     * host), never by value: the class is the fact a report needs to show a broker/app drift, and
     * it used to be dropped in silence.
     */
    private fun handleForumDeepLink(intent: Intent) {
        val raw = intent.dataString
        when (forumDeepLinkAction(raw)) {
            ATTACH_LOGS_ACTION -> handleAttachDeepLink(raw)
            else -> handleLoginDeepLink(raw)
        }
    }

    /** Whether any forum link reached this process before this one. */
    private fun forumColdStart(): Boolean =
        !forumLoginController.hasSeenAnyLink() && !forumAttachController.hasSeenAnyLink()

    private fun handleLoginDeepLink(raw: String?) {
        val coldStart = forumColdStart()
        when (val verdict = classifyForumLoginLink(raw)) {
            is ForumLinkVerdict.Accepted -> {
                forumEventsJournal.record(
                    ForumEvent.LINK_RECEIVED,
                    JournalField.Verdict("accepted"),
                    JournalField.Source(LinkSource.DEEP_LINK),
                    JournalField.Kind(ForumLinkKind.LOGIN),
                    JournalField.CrossDevice(verdict.link.crossDevice),
                    JournalField.ColdStart(coldStart),
                    JournalField.Referrer(referrer?.scheme),
                )
                forumLoginController.request(verdict.link)
            }
            is ForumLinkVerdict.Rejected -> {
                Logger.w("Ignoring a deep link the forum flow does not accept: ${verdict.reason}")
                forumEventsJournal.record(
                    ForumEvent.LINK_RECEIVED,
                    JournalField.Verdict(verdict.reason),
                    JournalField.Kind(ForumLinkKind.LOGIN),
                )
            }
        }
    }

    private fun handleAttachDeepLink(raw: String?) {
        val coldStart = forumColdStart()
        when (val verdict = classifyForumAttachLink(raw)) {
            is ForumAttachVerdict.Accepted -> {
                forumEventsJournal.record(
                    ForumEvent.LINK_RECEIVED,
                    JournalField.Verdict("accepted"),
                    JournalField.Source(LinkSource.DEEP_LINK),
                    JournalField.Kind(ForumLinkKind.ATTACH),
                    JournalField.PreTopic(verdict.link.isPreTopic),
                    JournalField.ColdStart(coldStart),
                    JournalField.Referrer(referrer?.scheme),
                )
                forumAttachController.request(verdict.link)
            }
            is ForumAttachVerdict.Rejected -> {
                Logger.w("Ignoring a deep link the attach flow does not accept: ${verdict.reason}")
                forumEventsJournal.record(
                    ForumEvent.LINK_RECEIVED,
                    JournalField.Verdict(verdict.reason),
                    JournalField.Kind(ForumLinkKind.ATTACH),
                )
            }
        }
    }

    private fun handleRequestVpnProfileIntent() {
        val prepareResult = prepareVpnSafe().merge()
        when (prepareResult) {
            is PrepareError.NotPrepared -> launchVpnPermission.launch(prepareResult.prepareIntent)
            // If legacy or other always on connect at let daemon generate a error state
            is PrepareError.OtherLegacyAlwaysOnVpn,
            is PrepareError.OtherAlwaysOnApp,
            Prepared -> dispatchWarrenConnect()
        }
    }
}

internal fun ComponentActivity.intents() =
    callbackFlow<Intent> {
        send(intent)
        // The launching intent is consumed once. A rotation or a low-memory
        // recreation re-delivers it otherwise, and a `forum-login` link that
        // was already approved (or expired) came back as a fresh prompt whose
        // approval could only meet "unknown session".
        if (intent.action == Intent.ACTION_VIEW) {
            setIntent(Intent(Intent.ACTION_MAIN))
        }

        val listener = Consumer<Intent> { intent -> trySend(intent) }

        addOnNewIntentListener(listener)

        awaitClose { removeOnNewIntentListener(listener) }
    }
