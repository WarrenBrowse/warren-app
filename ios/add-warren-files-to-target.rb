#!/usr/bin/env ruby
# frozen_string_literal: true

# Adds Warren-side Swift files to the WarrenVPN.xcodeproj WarrenVPN
# and WarrenRustRuntime targets. Idempotent: skips files already
# present in the project.
#
# Usage: ruby ios/add-warren-files-to-target.rb
#
# Run from the repo root or from `ios/`. Locates the .xcodeproj based
# on the script directory.

require "xcodeproj"

SCRIPT_DIR = File.dirname(File.expand_path(__FILE__))
PROJECT_PATH = File.join(SCRIPT_DIR, "WarrenVPN.xcodeproj")
project = Xcodeproj::Project.open(PROJECT_PATH)

# Map of (file path relative to `ios/`) -> target name.
FILES_TO_ADD = {
  # Port-forward abuse standing (warren-core doc 105): the envelope and the
  # signed poll, the feed and its banner, and their tests.
  "WarrenRustRuntime/WarrenAccountStanding.swift" => "WarrenRustRuntime",
  "WarrenRustRuntimeTests/WarrenAccountStandingTests.swift" => "WarrenRustRuntimeTests",
  "WarrenVPN/Classes/WarrenAccountStandingFeed.swift" => "WarrenVPN",
  "WarrenVPN/Notifications/Notification Providers/WarrenAccountStrikeNotificationProvider.swift" => "WarrenVPN",
  "WarrenVPNTests/MullvadVPN/Classes/WarrenAccountStandingFeedTests.swift" => "WarrenVPNTests",
  # UI appearance / brand tokens (consumed by both UIKit + SwiftUI).
  "WarrenVPN/UI appearance/UIColor+Warren.swift" => "WarrenVPN",

  # Wallet flow (UIKit shells + SwiftUI hosted views + Interactor + Keychain).
  # WarrenWalletKeychain moved to Shared/ so PacketTunnel
  # extension can read the wallet seed for actor.bindWalletSigningSeed.
  # Kept the WarrenVPN entry plus added PacketTunnelCore + PacketTunnel
  # via SHARED_MULTI_TARGET below.
  "Shared/WarrenWalletKeychain.swift" => "WarrenVPN",
  "WarrenVPN/View controllers/Wallet/WarrenMnemonicInputView.swift" => "WarrenVPN",
  "WarrenVPN/View controllers/Wallet/WarrenMnemonicDisplayView.swift" => "WarrenVPN",
  "WarrenVPN/View controllers/Wallet/WarrenWalletInteractor.swift" => "WarrenVPN",
  "WarrenVPN/View controllers/Wallet/WarrenWalletGenerateViewController.swift" => "WarrenVPN",
  "WarrenVPN/View controllers/Wallet/WarrenWalletImportViewController.swift" => "WarrenVPN",
  "WarrenVPN/View controllers/Wallet/WarrenWalletBackupViewController.swift" => "WarrenVPN",
  "WarrenVPN/View controllers/Wallet/WarrenWalletEraseViewController.swift" => "WarrenVPN",
  "WarrenVPN/View controllers/Wallet/WarrenWalletIdentityView.swift" => "WarrenVPN",
  "WarrenVPN/Coordinators/WarrenWalletCoordinator.swift" => "WarrenVPN",

  # Wallet-as-login: Create/Restore login coordinator + logout-wipe helper.
  "WarrenVPN/Coordinators/WarrenWalletLoginCoordinator.swift" => "WarrenVPN",
  "WarrenVPN/Classes/WarrenWalletLogout.swift" => "WarrenVPN",

  # Settings + Tunnel Warren-specific views.
  "WarrenVPN/View controllers/Tunnel/WarrenObfuscationIndicatorView.swift" => "WarrenVPN",

  # The hero framing, the formula every client replays from
  # `fixtures/client-rules/scenery_framing.json`.
  "WarrenVPN/View controllers/Tunnel/SceneryFraming.swift" => "WarrenVPN",
  "WarrenVPNTests/MullvadVPN/View controllers/Tunnel/SceneryFramingTests.swift" => "WarrenVPNTests",

  # Copying a secret without publishing it to Universal Clipboard.
  "WarrenVPN/Classes/WarrenSecureClipboard.swift" => "WarrenVPN",
  "WarrenVPNTests/MullvadVPN/Classes/WarrenSecureClipboardTests.swift" => "WarrenVPNTests",

  # The status card's two phase colours: the written tint and the filled accent.
  "WarrenVPNTests/MullvadVPN/View controllers/Tunnel/ConnectionPhaseColorTests.swift" => "WarrenVPNTests",

  # The signed incident report the exit key-change alert files.
  "WarrenRustRuntime/WarrenIncidentReport.swift" => "WarrenRustRuntime",
  "WarrenRustRuntimeTests/WarrenIncidentReportTests.swift" => "WarrenRustRuntimeTests",

  # What the attach and login flows record when a link reaches them.
  "WarrenVPNTests/MullvadVPN/Forum/WarrenForumFlowJournalTests.swift" => "WarrenVPNTests",

  # The adapter's pure seams, which only ever appeared in the corpus as a mock.
  "WarrenRustRuntimeTests/WarrenQuinnAdapterTests.swift" => "WarrenRustRuntimeTests",

  # "TROUBLE CONNECTING?", the banner a stalled connect never had.
  "WarrenVPN/Notifications/Notification Providers/WarrenConnectingStuckNotificationProvider.swift" => "WarrenVPN",
  "WarrenVPNTests/MullvadVPN/Notifications/WarrenConnectingStuckNotificationProviderTests.swift" => "WarrenVPNTests",

  # Where a typed forum code is routed, and what the journal says about it.
  "WarrenVPNTests/MullvadVPN/Forum/WarrenForumCodeFlowTests.swift" => "WarrenVPNTests",

  # No Swift source writes an API host out by hand.
  "WarrenVPNTests/MullvadVPN/Classes/WarrenApiHostResolutionTests.swift" => "WarrenVPNTests",

  # Speaking a status line that appears without focus moving.
  "WarrenVPN/Accessibility/WarrenAccessibilityAnnouncement.swift" => "WarrenVPN",

  # The evidence behind an exit-key change, shown in the alert that asks about it.
  "WarrenVPN/Classes/WarrenPinMismatchDetails.swift" => "WarrenVPN",
  "WarrenVPNTests/MullvadVPN/Classes/WarrenPinMismatchDetailsTests.swift" => "WarrenVPNTests",

  # The DAITA chip says what the datapath actually does.
  "WarrenVPNTests/MullvadVPN/View controllers/Tunnel/DaitaTruthfulnessTests.swift" => "WarrenVPNTests",

  # One location control with the shuffle on its side, no reconnect button.
  "WarrenVPNTests/MullvadVPN/View controllers/Tunnel/ConnectionViewActionsTests.swift" => "WarrenVPNTests",

  # Counting and canonicalizing a typed recovery phrase, so 24 words import.
  "WarrenVPN/View controllers/Wallet/WarrenMnemonicText.swift" => "WarrenVPN",
  "WarrenVPNTests/MullvadVPN/Wallet/WarrenMnemonicTextTests.swift" => "WarrenVPNTests",

  # Warren Quinn tunnel implementation + actor scaffold inside
  # `PacketTunnelCore` (slots next to GotaTunTunnelImplementation +
  # GotaTunActor, conforms `TunnelImplementation` + `PacketTunnelActorProtocol`).
  "PacketTunnelCore/Actor/WarrenQuinnActor.swift" => "PacketTunnelCore",
  "PacketTunnelCore/Actor/WarrenQuinnTunnelImplementation.swift" => "PacketTunnelCore",

  # Shared App Group key constants consumed by both
  # the PacketTunnel extension (producer) and the main app
  # (consumer). Wired into WarrenVPN target alongside the existing
  # Shared/* files (ApplicationConfiguration etc.).
  "Shared/WarrenAppGroupKey.swift" => "WarrenVPN",

  # WarrenRustRuntime FFI wrappers.
  "WarrenRustRuntime/WarrenWallet.swift" => "WarrenRustRuntime",
  "WarrenRustRuntime/WarrenAccountClient.swift" => "WarrenRustRuntime",
  "WarrenRustRuntime/WarrenQuinnAdapter.swift" => "WarrenRustRuntime",

  # No-op TunnelObfuscation stub. Provides the
  # namespace + protocol + enum surface that ProtocolObfuscator
  # consumes, without the Rust FFI dep (Warren's HTTP/3 mimicry is
  # baked into the warren-tunnel Quinn layer, not a local proxy).
  "WarrenRustRuntime/TunnelObfuscationTypes.swift" => "WarrenRustRuntime",

  # NAT-PMP settings + failover banner + App Group event observer
  # wired into TunnelViewController. (The old WarrenDaita/WarrenMultiHop
  # settings scaffolds were deleted from disk; do not re-add refs to
  # missing files or the build fails with "Build input files cannot
  # be found".)
  "WarrenVPN/View controllers/Settings/WarrenNatPmpSettingsView.swift" => "WarrenVPN",
  "WarrenVPN/View controllers/Tunnel/WarrenFailoverBannerView.swift" => "WarrenVPN",
  "WarrenVPN/View controllers/Tunnel/WarrenAppGroupEvents.swift" => "WarrenVPN",
  "WarrenVPN/View controllers/Tunnel/WarrenTunnelStatisticsView.swift" => "WarrenVPN",
  "WarrenVPN/View controllers/Settings/WarrenDiagnosticInfoView.swift" => "WarrenVPN",
  "WarrenVPN/View controllers/Settings/WarrenAboutView.swift" => "WarrenVPN",

  # Onboarding wizard 5-step (SwiftUI) + coordinator.
  "WarrenVPN/View controllers/Onboarding/OnboardingWizardView.swift" => "WarrenVPN",
  "WarrenVPN/Coordinators/OnboardingWizardCoordinator.swift" => "WarrenVPN",

  # Unit tests for the wallet flow + App Group events observer (run on
  # iOS Simulator).
  "WarrenVPNTests/MullvadVPN/Wallet/WarrenWalletKeychainTests.swift" => "WarrenVPNTests",
  "WarrenVPNTests/MullvadVPN/Wallet/WarrenWalletTests.swift" => "WarrenVPNTests",
  "WarrenVPNTests/MullvadVPN/Wallet/WarrenWalletInteractorTests.swift" => "WarrenVPNTests",
  "WarrenVPNTests/MullvadVPN/View controllers/Tunnel/WarrenAppGroupEventsTests.swift" =>
    "WarrenVPNTests",
  "WarrenVPNTests/MullvadVPN/Shared/WarrenAppGroupKeyTests.swift" => "WarrenVPNTests",
  "WarrenVPNTests/MullvadVPN/View controllers/Tunnel/WarrenTunnelStatisticsViewTests.swift" =>
    "WarrenVPNTests",
  "WarrenVPNTests/MullvadVPN/View controllers/Settings/WarrenDiagnosticInfoViewTests.swift" =>
    "WarrenVPNTests",
  "WarrenVPNTests/MullvadVPN/View controllers/Settings/WarrenAboutViewTests.swift" =>
    "WarrenVPNTests",
  "PacketTunnelCoreTests/WarrenQuinnActorTests.swift" => "PacketTunnelCoreTests",

  # Wallet-as-login unit tests: DeviceState synthesizer + route
  # decision. WarrenWalletRoutingTests references `nextWarrenRoutes`/
  # `AppRoute`; it compiles now that WarrenVPNTests is a HOSTED target
  # (TEST_HOST=WarrenVPN.app) and reaches app internals via
  # `@testable import WarrenVPN`.
  "WarrenVPNTests/MullvadVPN/WarrenWallet/WarrenWalletDeviceStateTests.swift" => "WarrenVPNTests",
  "WarrenVPNTests/MullvadVPN/WarrenWallet/WarrenWalletRoutingTests.swift" => "WarrenVPNTests",

  # i18n resources: Wallet + Settings + Onboarding tables for FR + EN.
  "Assets/Wallet.xcstrings" => "WarrenVPN",
  "Assets/Settings.xcstrings" => "WarrenVPN",
  "Assets/Onboarding.xcstrings" => "WarrenVPN",

  # Forced-update gate (signed ios.json manifest check): Rust verifier
  # facade, gate service, blocking screen, unit tests + signed fixture.
  "WarrenRustRuntime/WarrenVersionCheck.swift" => "WarrenRustRuntime",
  "WarrenVPN/Classes/WarrenAppVersionGate.swift" => "WarrenVPN",
  "WarrenVPN/View controllers/BlockedUpdate/WarrenBlockedUpdateView.swift" => "WarrenVPN",
  "WarrenVPNTests/MullvadVPN/WarrenVersionGate/WarrenAppVersionGateTests.swift" => "WarrenVPNTests",
  "WarrenVPNTests/MullvadVPN/WarrenVersionGate/ios-manifest.json" => "WarrenVPNTests",

  # Community-forum sign-in (doc 55): the product table read from Rust, the
  # forum identity store, the login flow, the sign-in code screen, the
  # account row, and their tests. The fixture loader is shared by both test
  # bundles (SHARED_MULTI_TARGET below).
  "WarrenRustRuntime/WarrenProductAnchors.swift" => "WarrenRustRuntime",
  "WarrenRustRuntime/WarrenForumIdentityStore.swift" => "WarrenRustRuntime",
  "WarrenVPN/Classes/WarrenForumLogin.swift" => "WarrenVPN",
  "WarrenVPN/View controllers/Settings/WarrenForumSignInCodeView.swift" => "WarrenVPN",
  "WarrenVPN/View controllers/Account/ForumHandleRow.swift" => "WarrenVPN",
  "WarrenVPNTests/Fixtures/ClientRulesFixtures.swift" => "WarrenVPNTests",
  "WarrenVPNTests/MullvadVPN/Forum/WarrenForumLinkTests.swift" => "WarrenVPNTests",
  "WarrenVPNTests/MullvadVPN/Forum/WarrenForumLoginCopyTests.swift" => "WarrenVPNTests",
  "WarrenVPNTests/MullvadVPN/Forum/WarrenForumIdentityStoreTests.swift" => "WarrenVPNTests",
  "WarrenRustRuntimeTests/WarrenProductAnchorsTests.swift" => "WarrenRustRuntimeTests",

  # The forum page's attach-logs flow (doc 55): the link parser shares the
  # login's file; the flow, its consent view, the typed-code router, the
  # events journal, the report collector, the gzip framing and the FFI
  # decoders are new, with their tests.
  "WarrenRustRuntime/WarrenGzip.swift" => "WarrenRustRuntime",
  "WarrenVPN/Classes/WarrenForumAttach.swift" => "WarrenVPN",
  "WarrenVPN/Classes/WarrenForumCodeFlow.swift" => "WarrenVPN",
  "WarrenVPN/Classes/WarrenForumEventsJournal.swift" => "WarrenVPN",
  "WarrenVPN/Classes/WarrenProblemReport.swift" => "WarrenVPN",
  "WarrenVPN/View controllers/Settings/WarrenForumAttachConsentView.swift" => "WarrenVPN",
  "WarrenRustRuntimeTests/WarrenForumAttachOutcomeTests.swift" => "WarrenRustRuntimeTests",
  "WarrenRustRuntimeTests/WarrenGzipTests.swift" => "WarrenRustRuntimeTests",
  "WarrenVPNTests/MullvadVPN/Forum/WarrenForumAttachPromptStateTests.swift" => "WarrenVPNTests",
  "WarrenVPNTests/MullvadVPN/Forum/WarrenForumEventsJournalTests.swift" => "WarrenVPNTests",
  "WarrenVPNTests/MullvadVPN/Forum/WarrenForumAttachCopyTests.swift" => "WarrenVPNTests",
  # The upload from an approval to the FFI call, and the report consolidation,
  # are pure over WarrenRustRuntime so they compile into the non-hosted test
  # bundle too (SHARED_MULTI_TARGET) and run on a Mac with no signing identity.
  "WarrenVPN/Classes/WarrenForumAttachUpload.swift" => "WarrenVPN",
  "WarrenRustRuntimeTests/WarrenProblemReportTests.swift" => "WarrenRustRuntimeTests",
  "WarrenRustRuntimeTests/WarrenForumAttachUploadTests.swift" => "WarrenRustRuntimeTests",

  # The one way into a purchase, which the App Store build never makes.
  "WarrenVPN/Classes/WarrenPurchaseEntry.swift" => "WarrenVPN",
  "WarrenVPNTests/MullvadVPN/Classes/WarrenPurchaseEntryTests.swift" => "WarrenVPNTests",
  # The website pages a build may link, none that sells on the App Store build.
  "WarrenVPN/Classes/WarrenWebsitePage.swift" => "WarrenVPN",
  "WarrenVPNTests/MullvadVPN/Classes/WarrenWebsitePageTests.swift" => "WarrenVPNTests",
  # The links the App Store build may not open, the rule Android's Play build keeps.
  "WarrenVPN/Classes/WarrenStoreRestrictedLink.swift" => "WarrenVPN",
  "WarrenVPNTests/MullvadVPN/Classes/WarrenStoreRestrictedLinkTests.swift" => "WarrenVPNTests",

  # Coexistence: this build stands down when a higher-priority product
  # environment (prod, then staging) is installed beside it.
  "WarrenVPN/Classes/WarrenEnvStandDown.swift" => "WarrenVPN",
  "WarrenVPN/Notifications/Notification Providers/WarrenEnvStandDownNotificationProvider.swift" =>
    "WarrenVPN",
  "WarrenVPNTests/MullvadVPN/Classes/WarrenEnvStandDownTests.swift" => "WarrenVPNTests",
  "WarrenVPNTests/MullvadVPN/Notifications/WarrenEnvStandDownNotificationProviderTests.swift" =>
    "WarrenVPNTests",

  # The launch announcement: the Rust verifier facade, the foreground feed,
  # the banner, the full view, and their tests.
  "WarrenRustRuntime/WarrenAnnouncements.swift" => "WarrenRustRuntime",
  "WarrenVPN/Classes/WarrenLaunchAnnouncements.swift" => "WarrenVPN",
  "WarrenVPN/Notifications/Notification Providers/WarrenAnnouncementNotificationProvider.swift" =>
    "WarrenVPN",
  "WarrenVPN/View controllers/Announcement/WarrenAnnouncementView.swift" => "WarrenVPN",
  "WarrenRustRuntimeTests/WarrenAnnouncementsTests.swift" => "WarrenRustRuntimeTests",
  "WarrenVPNTests/MullvadVPN/Classes/WarrenLaunchAnnouncementsTests.swift" => "WarrenVPNTests",
  "WarrenVPNTests/MullvadVPN/Notifications/WarrenAnnouncementNotificationProviderTests.swift" =>
    "WarrenVPNTests",

  # The community forum's activity surface: the broadcast digest that raises
  # the header badge, the caller's own panel behind it, and the rules
  # `fixtures/client-rules/forum_activity.json` pins for all three clients.
  "WarrenRustRuntime/WarrenForumActivityClient.swift" => "WarrenRustRuntime",
  "WarrenRustRuntimeTests/WarrenForumActivityClientTests.swift" => "WarrenRustRuntimeTests",
  "WarrenVPN/Classes/WarrenForumActivity.swift" => "WarrenVPN",
  "WarrenVPN/Classes/WarrenForumDigestPoller.swift" => "WarrenVPN",
  "WarrenVPNTests/MullvadVPN/Forum/WarrenForumActivityTests.swift" => "WarrenVPNTests",
  "WarrenVPNTests/MullvadVPN/Forum/WarrenForumDigestPollerTests.swift" => "WarrenVPNTests",
  "WarrenVPN/Classes/WarrenForumActivityAlert.swift" => "WarrenVPN",
  "WarrenVPN/Classes/WarrenForumActivityPanel.swift" => "WarrenVPN",
  "WarrenVPN/Classes/WarrenForumActivityRow.swift" => "WarrenVPN",
  "WarrenVPN/View controllers/Forum/WarrenForumActivityView.swift" => "WarrenVPN",
  "WarrenVPN/Coordinators/WarrenForumActivityCoordinator.swift" => "WarrenVPN",
  "WarrenVPNTests/MullvadVPN/Forum/WarrenForumActivityPanelTests.swift" => "WarrenVPNTests",

  # What the user is told when trusting a key does not take: a key that
  # changed twice, and an exit that has simply left the roster.
  "WarrenVPN/Classes/WarrenPinTrustOutcome.swift" => "WarrenVPN",
  "WarrenVPNTests/MullvadVPN/Classes/WarrenPinTrustOutcomeTests.swift" => "WarrenVPNTests",

  # The recovery phrase, held somewhere it can actually be erased. In the
  # runtime framework beside `WarrenWallet`, which is what consumes it.
  "WarrenRustRuntime/WarrenSecureMnemonic.swift" => "WarrenRustRuntime",
  "WarrenVPNTests/MullvadVPN/Wallet/WarrenSecureMnemonicTests.swift" => "WarrenVPNTests",

  # What a marked build is, and what its network costs the user in speed.
  "WarrenRustRuntime/WarrenNetworkInfo.swift" => "WarrenRustRuntime",
  "WarrenRustRuntimeTests/WarrenNetworkInfoTests.swift" => "WarrenRustRuntimeTests",
  "WarrenVPN/Classes/WarrenBetaExplanation.swift" => "WarrenVPN",
  "WarrenVPNTests/MullvadVPN/Classes/WarrenBetaExplanationTests.swift" => "WarrenVPNTests",

  # "SERVER NOT FORWARDING TRAFFIC": the one verdict that can see an exit
  # which answers keep-alives while forwarding nothing.
  "WarrenVPN/Notifications/Notification Providers/WarrenPathHealthNotificationProvider.swift" =>
    "WarrenVPN",
  "WarrenVPNTests/MullvadVPN/Notifications/WarrenPathHealthNotificationProviderTests.swift" =>
    "WarrenVPNTests",

  # Port forwarding: what the screen shows for each mapping the exit reports.
  "WarrenVPN/Classes/WarrenPortForwarding.swift" => "WarrenVPN",
  "WarrenVPNTests/MullvadVPN/View controllers/Settings/WarrenPortForwardingTests.swift" =>
    "WarrenVPNTests",

  # The non-prod markers: the name iOS gives the VPN configuration in
  # Settings, General, VPN and Device Management, and the header chip.
  "WarrenVPNTests/MullvadVPN/TunnelManager/TunnelConfigurationTests.swift" => "WarrenVPNTests",
  "WarrenVPNTests/MullvadVPN/Classes/HeaderBarViewTests.swift" => "WarrenVPNTests",

  # The theme choice (system, dark, light).
  "WarrenVPN/UI appearance/WarrenTheme.swift" => "WarrenVPN",
  "WarrenVPNTests/MullvadVPN/Classes/WarrenThemeTests.swift" => "WarrenVPNTests",

  # The connect screen's themed surfaces, copied from design-tokens.json and
  # held to it by a test.
  "WarrenVPN/View controllers/Tunnel/ConnectionView/ConnectSurface.swift" => "WarrenVPN",
  "WarrenVPNTests/MullvadVPN/View controllers/Tunnel/ConnectSurfaceTests.swift" => "WarrenVPNTests",

  # The home: a framed scenery hero over the status, the controls, the chips
  # and the account footer, with its geometry held to design-tokens.json.
  "WarrenVPN/View controllers/Tunnel/Home/HomeMetrics.swift" => "WarrenVPN",
  "WarrenVPN/View controllers/Tunnel/Home/HomeStatus.swift" => "WarrenVPN",
  "WarrenVPN/View controllers/Tunnel/Home/HomeLocation.swift" => "WarrenVPN",
  "WarrenVPN/View controllers/Tunnel/Home/HomeTimeLeft.swift" => "WarrenVPN",
  "WarrenVPN/View controllers/Tunnel/Home/HomeView.swift" => "WarrenVPN",
  "WarrenVPN/View controllers/Tunnel/Home/HomeControlsView.swift" => "WarrenVPN",
  "WarrenVPN/View controllers/Tunnel/Home/HomeFooterView.swift" => "WarrenVPN",
  "WarrenVPN/View controllers/Tunnel/Home/HomeViewController.swift" => "WarrenVPN",
  "WarrenVPNTests/MullvadVPN/View controllers/Tunnel/HomeMetricsTests.swift" => "WarrenVPNTests",
  "WarrenVPNTests/MullvadVPN/View controllers/Tunnel/HomeStatusTests.swift" => "WarrenVPNTests",
  "WarrenVPNTests/MullvadVPN/View controllers/Tunnel/HomeLocationTests.swift" => "WarrenVPNTests",
  "WarrenVPNTests/MullvadVPN/View controllers/Tunnel/HomeTimeLeftTests.swift" => "WarrenVPNTests",
  "WarrenVPNTests/MullvadVPN/View controllers/Tunnel/HomeScreenshotTests.swift" => "WarrenVPNTests",

  # Instrument Sans and JetBrains Mono, bundled under the OFL with their
  # licences, and the faces the code asks for.
  "WarrenVPN/UI appearance/WarrenFonts.swift" => "WarrenVPN",
  "WarrenVPNTests/MullvadVPN/UI appearance/WarrenFontsTests.swift" => "WarrenVPNTests",
  "WarrenVPN/Supporting Files/Fonts/InstrumentSans-Regular.ttf" => "WarrenVPN",
  "WarrenVPN/Supporting Files/Fonts/InstrumentSans-Medium.ttf" => "WarrenVPN",
  "WarrenVPN/Supporting Files/Fonts/InstrumentSans-SemiBold.ttf" => "WarrenVPN",
  "WarrenVPN/Supporting Files/Fonts/InstrumentSans-Bold.ttf" => "WarrenVPN",
  "WarrenVPN/Supporting Files/Fonts/JetBrainsMono-Regular.ttf" => "WarrenVPN",
  "WarrenVPN/Supporting Files/Fonts/JetBrainsMono-Medium.ttf" => "WarrenVPN",
  "WarrenVPN/Supporting Files/Fonts/InstrumentSans-OFL.txt" => "WarrenVPN",
  "WarrenVPN/Supporting Files/Fonts/JetBrainsMono-OFL.txt" => "WarrenVPN",

  # The account's devices (warren-core doc 115): the app's registry
  # configuration at launch, the list, its model and their tests.
  "WarrenVPN/Classes/WarrenDeviceLaunch.swift" => "WarrenVPN",
  "WarrenVPNTests/MullvadVPN/DeviceList/WarrenDeviceLaunchTests.swift" => "WarrenVPNTests",
  "WarrenRustRuntime/WarrenDeviceRegistryClient.swift" => "WarrenRustRuntime",
  "WarrenRustRuntimeTests/WarrenDeviceRegistryClientTests.swift" => "WarrenRustRuntimeTests",
  "WarrenVPN/View controllers/DeviceList/DeviceListPresentation.swift" => "WarrenVPN",
  "WarrenVPN/View controllers/DeviceList/DeviceManaging.swift" => "WarrenVPN",
  "WarrenVPN/View controllers/DeviceList/DeviceRowView.swift" => "WarrenVPN",
  "WarrenVPN/View controllers/DeviceList/DeviceListView.swift" => "WarrenVPN",
  "WarrenVPN/View controllers/DeviceList/DeviceManagementView.swift" => "WarrenVPN",
  "WarrenVPN/View controllers/Account/AccountDeviceRow.swift" => "WarrenVPN",
  "WarrenVPNTests/MullvadVPN/DeviceList/DeviceListPresentationTests.swift" => "WarrenVPNTests",
  "WarrenVPNTests/MullvadVPN/DeviceList/DeviceManagementViewModelTests.swift" => "WarrenVPNTests",
  "WarrenVPNTests/MullvadVPN/DeviceList/DeviceListCopyTests.swift" => "WarrenVPNTests",
  "WarrenVPNTests/MullvadVPN/DeviceList/DeviceBannerRoutingTests.swift" => "WarrenVPNTests",
  "WarrenVPNTests/MullvadVPN/DeviceList/DeviceScreenshotTests.swift" => "WarrenVPNTests",

  # The out-of-time route outlives the voucher sheet it opens.
  "WarrenVPNTests/MullvadVPN/Coordinators/OutOfTimeCoordinatorTests.swift" => "WarrenVPNTests",
}.freeze

# Files that need to live in MULTIPLE targets (mirrors the Mullvad
# `Shared/` pattern : each target compiles its own copy via PBXBuildFile
# entries pointing at the same file_ref). Hash key is path ; value is
# the array of *additional* target names beyond what FILES_TO_ADD
# declares.
SHARED_MULTI_TARGET = {
  "Shared/WarrenAppGroupKey.swift" => %w[PacketTunnelCore PacketTunnel],
  "Shared/WarrenWalletKeychain.swift" => %w[PacketTunnelCore PacketTunnel],
  "WarrenVPNTests/Fixtures/ClientRulesFixtures.swift" => %w[WarrenRustRuntimeTests],
  # The attach-logs report and upload, exercised in the non-hosted bundle with
  # the consolidation they build on.
  "WarrenVPN/Classes/ConsolidatedApplicationLog.swift" => %w[WarrenRustRuntimeTests],
  "WarrenVPN/Extensions/NSRegularExpression+IPAddress.swift" => %w[WarrenRustRuntimeTests],
  "WarrenVPN/Classes/WarrenProblemReport.swift" => %w[WarrenRustRuntimeTests],
  "WarrenVPN/Classes/WarrenForumAttachUpload.swift" => %w[WarrenRustRuntimeTests],
}.freeze

# Find or create a PBXGroup at the relative path. Walks the group tree
# under the project main group and creates missing intermediate groups.
def find_or_create_group(project, relative_path)
  parts = relative_path.split(File::SEPARATOR)
  group = project.main_group
  parts.each do |segment|
    next if segment.empty?
    child = group.children.find { |c| c.is_a?(Xcodeproj::Project::Object::PBXGroup) && c.display_name == segment }
    if child.nil?
      child = group.new_group(segment, segment)
    end
    group = child
  end
  group
end

added = []
skipped = []

FILES_TO_ADD.each do |rel_path, target_name|
  target = project.targets.find { |t| t.name == target_name }
  if target.nil?
    warn "Target #{target_name.inspect} not found, skipping #{rel_path}"
    next
  end

  is_resource = rel_path.end_with?(".xcstrings", ".plist", ".png", ".pdf", ".json", ".ttf", ".txt")

  # Check if a file ref with this path already exists anywhere.
  existing_ref = project.files.find { |f| f.real_path.to_s == File.join(SCRIPT_DIR, rel_path) }
  if existing_ref
    skipped << rel_path
    if is_resource
      unless target.resources_build_phase.files_references.include?(existing_ref)
        target.resources_build_phase.add_file_reference(existing_ref)
      end
    else
      unless target.source_build_phase.files_references.include?(existing_ref)
        target.add_file_references([existing_ref])
      end
    end
    next
  end

  # Determine the parent group from the path (everything except the filename).
  parent_dir = File.dirname(rel_path)
  parent_group = find_or_create_group(project, parent_dir)

  # Add file reference under the parent group.
  file_ref = parent_group.new_reference(File.basename(rel_path))

  if is_resource
    target.resources_build_phase.add_file_reference(file_ref)
  else
    target.add_file_references([file_ref])
  end

  added << rel_path
end

# Add SHARED_MULTI_TARGET extra wires after primary pass so file_refs
# always exist (so we hit the `existing_ref` branch above and just
# attach to the secondary target's source build phase).
SHARED_MULTI_TARGET.each do |rel_path, extra_targets|
  existing_ref = project.files.find { |f| f.real_path.to_s == File.join(SCRIPT_DIR, rel_path) }
  unless existing_ref
    warn "SHARED_MULTI_TARGET: file_ref for #{rel_path} not yet present, skipping"
    next
  end
  extra_targets.each do |target_name|
    target = project.targets.find { |t| t.name == target_name }
    if target.nil?
      warn "SHARED_MULTI_TARGET: target #{target_name} not found, skipping"
      next
    end
    next if target.source_build_phase.files_references.include?(existing_ref)
    target.add_file_references([existing_ref])
    added << "#{rel_path} -> #{target_name}"
  end
end

if added.empty? && skipped.size == FILES_TO_ADD.size
  puts "All files already present in the project. No changes."
else
  project.save
  puts "Added #{added.size} files:"
  added.each { |p| puts "  + #{p}" }
  puts "Skipped (already present): #{skipped.size}"
  skipped.each { |p| puts "  = #{p}" }
end
