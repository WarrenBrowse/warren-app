import { exec, execFile } from 'child_process';
import { createHash } from 'crypto';
import {
  app,
  BrowserWindow,
  clipboard,
  nativeTheme,
  powerMonitor,
  session,
  shell,
  systemPreferences,
} from 'electron';
import fs from 'fs';
import os from 'os';
import * as path from 'path';
import util from 'util';
import { gzipSync } from 'zlib';

import { accountOutOfTime, hasExpired } from '../shared/account-expiry';
import { banInForce } from '../shared/account-standing';
import {
  ISplitTunnelingApplication,
  ISplitTunnelingAppListRetriever,
} from '../shared/application-types';
import { urls } from '../shared/constants';
import { DaemonAccessRefusal } from '../shared/daemon-access-refusal';
import {
  AccessMethodSetting,
  AppRouteStatus,
  AppRoutingSettings,
  DaemonAppUpgradeEvent,
  DaemonEvent,
  DeviceEvent,
  DisconnectSource,
  IRelayListWithEndpointData,
  ISettings,
  NatPmpStatus,
  TunnelState,
  WarrenAccountBan,
  WarrenAccountStrikeNotice,
  WarrenStatus,
} from '../shared/daemon-rpc-types';
import { ForumAttachResult, IForumAttachRequest } from '../shared/forum-attach';
import { ForumIdentity } from '../shared/forum-identity';
import { IForumLoginRequest } from '../shared/forum-login';
import {
  ForumReportLogsResult,
  ForumReportResult,
  ForumReportSaveOutcome,
  forumReportSummary,
  IForumReportForm,
} from '../shared/forum-report';
import { messages, relayLocations } from '../shared/gettext';
import { guiSettingsForRenderer, SYSTEM_PREFERRED_LOCALE_KEY } from '../shared/gui-settings-state';
import { setIpcSenderPolicy } from '../shared/ipc-helpers';
import { ITranslations, MacOsScrollbarVisibility } from '../shared/ipc-schema';
import { IChangelog, IHistoryObject } from '../shared/ipc-types';
import log, { ConsoleOutput, Logger } from '../shared/logging';
import { LogLevel } from '../shared/logging-types';
import {
  RenewalActionRequiredNotificationProvider,
  RenewalDisabledNotificationProvider,
  RenewalFailedNotificationProvider,
  RenewalPriceIncreaseSkippedNotificationProvider,
  RenewalReceiptNotificationProvider,
  RenewalReminderNotificationProvider,
  RenewalUpcomingNotificationProvider,
} from '../shared/notifications';
import {
  SystemNotification,
  SystemNotificationCategory,
} from '../shared/notifications/notification';
import { RenewalUiState } from '../shared/renewal';
import { RoutePath } from '../shared/routes';
import {
  isTorrentClientConfigError,
  TorrentClientKind,
  TorrentClientStatus,
} from '../shared/torrent-client';
import { shortenWarrenPubKey } from '../shared/utils';
import Account, { AccountDelegate, LocaleProvider } from './account';
import AppUpgrade from './app-upgrade';
import { getOpenAtLogin } from './autostart';
import BanLiftWatch from './ban-lift-watch';
import { readChangelog, setChangelogLocale } from './changelog';
import {
  CommandLineOptions,
  printCommandLineOptions,
  printElectronOptions,
} from './command-line-options';
import { connectHandlingRefusal } from './connect-refusal';
import { daemonAccessRefusal } from './daemon-access';
import { DaemonRpc, SubscriptionListener } from './daemon-rpc';
import { registerDeviceIpc } from './devices';
import { updateNotificationDisabled } from './env-switches';
import Expectation from './expectation';
import ForumActivityMonitor, { ForumActivityMonitorDelegate } from './forum-activity-monitor';
import {
  approveForumAttach,
  cancelForumAttach,
  collectAttachPreview,
  ParsedForumAttach,
  parseForumAttachUrl,
  resolveApprovedReport,
} from './forum-attach';
import { forumDigestDemand, ForumDigestDemandReporter } from './forum-digest-demand';
import {
  approveForumLogin,
  cancelForumLogin,
  findForumDeepLinkArg,
  FORUM_DEEP_LINK_SCHEME,
  ForumCodeProtection,
  forumLoginRequestFromCode,
  parseForumLoginUrl,
  PENDING_ATTACH_MAX_AGE_MS,
  PENDING_LOGIN_MAX_AGE_MS,
  PendingForumHandoff,
  PendingForumRequest,
  planForumLoginApproval,
  trustedForumLoginRequest,
} from './forum-login';
import { fetchForumNotifications, markForumNotificationsSeen } from './forum-notifications';
import {
  desktopOsVersion,
  ForumReportFacts,
  forumReportPlatform,
  reportSaveFileName,
  sendForumReport,
  sendForumReportLogs,
} from './forum-report';
import SafeStorageForumIdentityStore from './forum-store';
import { ConnectionObserver } from './grpc-client';
import { IpcMainEventChannel } from './ipc-event-channel';
import { appPageSenderPolicy } from './ipc-sender-policy';
import { readLicenseText } from './license';
import { findIconPath } from './linux-desktop-entry';
import { pairWindowWithDesktopEntry } from './linux-desktop-identity';
import { loadTranslations } from './load-translations';
import {
  backupLogFile,
  cleanUpLogDirectory,
  createLoggingDirectory,
  FileOutput,
  getMainLogPath,
  getRendererLogPath,
  IpcInput,
  OLD_LOG_FILES,
} from './logging';
import { MnemonicClipboardGuard } from './mnemonic-clipboard';
import NotificationController, {
  NotificationControllerDelegate,
  NotificationSender,
} from './notification-controller';
import { loadOptionalModule } from './optional-module';
import { PENDING_PURCHASES_FILE, SealedPendingPurchaseStore } from './pending-purchase-store';
import { isMacOs13OrNewer } from './platform-version';
import { ForwardedPortFile, renderForwardedPortFile } from './port-forward-status-file';
import { readSeenPorts, serializeSeenPorts, writeSeenPorts } from './port-forwarding-seen';
import { PortForwardingWatcher } from './port-forwarding-watcher';
import * as problemReport from './problem-report';
import { resolveBin } from './proc';
import {
  createRenderProcessGoneHandler,
  installProcessErrorHandlers,
} from './process-error-handlers';
import PurchaseFlow from './purchase-flow';
import ReconnectionBackoff from './reconnection-backoff';
import RenewalFlow, {
  fetchRenewalHandoff,
  fetchRenewalPrice,
  RenewalNotice,
  RenewOutcome,
  renewOutcomeOfHttpStatus,
} from './renewal-flow';
import { RenewalNoticeArchive, renewalNoticeDocument, renewalNoticeHtml } from './renewal-notice';
import SafeStorageRenewalStore from './renewal-store';
import { ScreenProtection } from './screen-protection';
import Settings, { SettingsDelegate } from './settings';
import { createTorrentClientAdapter } from './torrent-client/adapters';
import { TorrentClientConfigStore } from './torrent-client/config';
import {
  SafeStorageSecretStore,
  SealedTorrentClientPasswordStore,
  TORRENT_CLIENT_PASSWORD_FILE,
} from './torrent-client/password-store';
import { TorrentClientSync } from './torrent-client/sync';
import TunnelStateHandler, {
  TunnelStateHandlerDelegate,
  TunnelStateProvider,
} from './tunnel-state';
import UserInterface, { UserInterfaceDelegate } from './user-interface';
import Version, { GUI_VERSION } from './version';
import { announcementUrlToOpen } from './warren-announcement-links';
import { fetchWarrenNetworkStats } from './warren-network-stats';
import WithdrawablePurchases, { WITHDRAWABLE_PURCHASES_FILE } from './withdrawable-purchases';

const execAsync = util.promisify(exec);

const ALLOWED_PERMISSIONS = ['clipboard-sanitized-write'];

const SANDBOX_DISABLED = app.commandLine.hasSwitch('no-sandbox');
const UPDATE_NOTIFICATION_DISABLED = updateNotificationDisabled(process.env);
const DAEMON_ACCESS_RETRY_MS = 60_000;

class ApplicationMain
  implements
    NotificationSender,
    TunnelStateProvider,
    LocaleProvider,
    NotificationControllerDelegate,
    UserInterfaceDelegate,
    TunnelStateHandlerDelegate,
    SettingsDelegate,
    AccountDelegate,
    ForumActivityMonitorDelegate
{
  private daemonRpc: DaemonRpc;

  private notificationController = new NotificationController(this);
  private version: Version;
  private settings: Settings;
  private account: Account;
  private appUpgrade: AppUpgrade;
  private userInterface?: UserInterface;
  private tunnelState = new TunnelStateHandler(this);

  private daemonEventListener?: SubscriptionListener<DaemonEvent>;
  private daemonAppUpgradeEventListener?: SubscriptionListener<DaemonAppUpgradeEvent>;
  // Subscription to the daemon WarrenStatusUpdates push stream.
  // Created on every successful daemon reconnect and torn down on
  // disconnect, mirroring the daemonEventListener lifecycle.
  private warrenStatusListener?: SubscriptionListener<WarrenStatus>;
  // Last snapshot seen on that stream, replayed to the renderer in the
  // initial state (see `IAppStateSnapshot.warrenStatus`): the stream's own
  // first item lands during the daemon bootstrap, before the renderer can
  // listen, so a value that never changes again would otherwise never be
  // seen by the UI.
  private warrenStatus?: WarrenStatus;
  // Subscription to the daemon NatPmpStatusUpdates push stream.
  // Same lifecycle as warrenStatusListener.
  private natPmpStatusListener?: SubscriptionListener<NatPmpStatus>;
  // Baseline of that stream, reset with the subscription so the replay the
  // daemon sends on reconnect is never announced as a change.
  private portForwardingWatcher = new PortForwardingWatcher();
  private seenPortsLoaded = false;
  private seenPortsContent?: string;
  // Last snapshot of that stream, and the machine-readable file it feeds. A
  // torrent client learns its port from the file rather than from the window,
  // so it is republished on every snapshot AND on every tunnel-state change.
  private natPmpStatus?: NatPmpStatus;
  private natPmpStatusReceivedAt = 0;
  private forwardedPortFile = new ForwardedPortFile();
  // The torrent client the forwarded port is written into, and the controller
  // that writes it. Fed the very same `PortChange[]` the notification is fed,
  // so the app can never tell the user one port and the client another.
  // The password is sealed in its own blob under the user-data directory,
  // beside the renewal mandate and the forum identity; `gui_settings.json`
  // keeps only which client, where, and which rule. The path is resolved
  // lazily because `app.getPath` is not answerable before the app is ready.
  private torrentClientPasswords = new SealedTorrentClientPasswordStore(
    new SafeStorageSecretStore(),
    () => path.join(app.getPath('userData'), TORRENT_CLIENT_PASSWORD_FILE),
  );
  private torrentClientConfig = new TorrentClientConfigStore(
    this.torrentClientPasswords,
    () => this.settings.gui.torrentClient,
    (value) => {
      this.settings.gui.torrentClient = value;
    },
  );
  private torrentClientSync = new TorrentClientSync({
    config: () => this.torrentClientConfig.config(),
    password: () => this.torrentClientConfig.password(),
    natPmpSettings: () => this.settings.warrenNatPmp,
    setNatPmpSettings: (settings) => this.daemonRpc.setNatPmpSettings(settings),
    natPmpStatus: () => this.natPmpStatus,
    setRule: (rule) => this.torrentClientConfig.setRule(rule),
    adapterFor: (config, password) =>
      createTorrentClientAdapter({
        // `onChanges` and every call below refuse to run on a config whose
        // kind is `none`, so the cast only ever sees a real client.
        kind: config.kind as TorrentClientKind,
        url: config.url,
        username: config.username,
        password: password ?? '',
        fetch,
      }),
    onStatus: (status) => {
      this.torrentClientStatus = status;
      IpcMainEventChannel.torrentClient.notify?.(status);
    },
    sleep: (ms) => new Promise((resolve) => setTimeout(resolve, ms)),
    now: () => Date.now(),
  });
  private torrentClientStatus?: TorrentClientStatus;
  private reconnectBackoff = new ReconnectionBackoff();
  private beforeFirstDaemonConnection = true;
  private isPerformingPostUpgrade = false;
  private daemonAllowed?: boolean;
  private daemonAccessRefusal: DaemonAccessRefusal | null = null;
  private daemonAccessRetry?: NodeJS.Timeout;
  private quitInitiated = false;

  private linuxSplitTunneling?: typeof import('./linux-split-tunneling');
  private splitTunneling?: ISplitTunnelingAppListRetriever;
  private splitTunnelingSupported = false;

  private tunnelStateExpectation?: Expectation;

  // The UI locale which is set once from onReady handler
  private locale = 'en';

  private rendererLog?: Logger;
  private translations: ITranslations = { locale: this.locale };

  private splitTunnelingApplications?: ISplitTunnelingApplication[];

  private appRouteStatus: AppRouteStatus[] = [];
  private appRoutingApplications?: ISplitTunnelingApplication[];
  // Scanning the desktop entries and resolving every command is slow, and the
  // app list rarely changes while the app runs.
  private linuxPathBasedApplications?: Promise<ISplitTunnelingApplication[]>;

  private macOsScrollbarVisibility?: MacOsScrollbarVisibility;

  private changelog?: IChangelog;

  private navigationHistory?: IHistoryObject;

  private pendingForumLogin = new PendingForumRequest<IForumLoginRequest>(PENDING_LOGIN_MAX_AGE_MS);
  private pendingForumHandoff = new PendingForumHandoff();
  private screenProtection = new ScreenProtection((protect) =>
    this.userInterface?.setContentProtection(protect),
  );
  private forumCodeProtection = new ForumCodeProtection((protect) =>
    this.screenProtection.setForumCode(protect),
  );
  private forumIdentityStore = new SafeStorageForumIdentityStore();
  private mnemonicClipboardGuard = new MnemonicClipboardGuard(clipboard);
  private forumActivityMonitor = new ForumActivityMonitor(this);
  private forumDigestDemand = new ForumDigestDemandReporter((demand) =>
    this.daemonRpc.setWarrenForumDigestDemand(demand),
  );
  // Last count the monitor published, replayed in the initial state: the
  // renderer boots after the first digest has already been matched.
  private forumUnread = 0;
  // A request replaced by a newer link or left to expire takes the report it
  // collected with it, so repeated links do not pile reports up in the OS
  // temp dir.
  private pendingForumAttach = new PendingForumRequest<IForumAttachRequest>(
    PENDING_ATTACH_MAX_AGE_MS,
    (request) => this.deleteCollectedReport(request.reportId),
  );

  private purchaseFlow: PurchaseFlow;
  private purchaseFlowResumed = false;
  // A ban pauses the client-side renewal and holds back the redemption of a
  // pulled voucher; its end, by a lift or by its lapse, resumes both.
  private banWatch = new BanLiftWatch((banned) => {
    this.renewalFlow?.maybeSchedule();
    if (!banned) {
      void this.purchaseFlow?.checkPendingNow(true);
    }
  });
  private renewalFlow: RenewalFlow;
  private renewalNotices = new RenewalNoticeArchive(
    path.join(app.getPath('userData'), 'renewal-notices'),
  );
  // The purchases this app redeemed, kept sealed on the device for their
  // 14-day withdrawal period only.
  private withdrawablePurchases = new WithdrawablePurchases(
    new SealedPendingPurchaseStore(new SafeStorageSecretStore(), () =>
      path.join(app.getPath('userData'), WITHDRAWABLE_PURCHASES_FILE),
    ),
  );

  private relayList?: IRelayListWithEndpointData;

  private currentApiAccessMethod?: AccessMethodSetting;

  public constructor() {
    this.daemonRpc = new DaemonRpc(
      new ConnectionObserver(this.onDaemonConnected, this.onDaemonDisconnected),
    );

    this.version = new Version(this, this.daemonRpc, UPDATE_NOTIFICATION_DISABLED);
    this.settings = new Settings(this, this.daemonRpc, this.version.currentVersion);
    this.account = new Account(this, this.daemonRpc);
    this.appUpgrade = new AppUpgrade(this.daemonRpc);
    // The purchase URL is built here from the allowlisted constant,
    // never from renderer input, so it can go straight to the shell.
    this.purchaseFlow = new PurchaseFlow(
      {
        pullPurchaseVoucher: (code) => this.daemonRpc.pullPurchaseVoucher(code),
        submitVoucher: (voucher) => this.account.submitVoucher(voucher),
        openUrl: (url) => shell.openExternal(url),
        notifyPurchasePolling: (polling) => IpcMainEventChannel.account.notifyPurchase?.(polling),
        // Redemption credits whoever is logged in, so purchases are
        // stamped with a non-reversible account tag (never the raw
        // pubkey: gui_settings.json must stay identity-free).
        accountTag: () => this.currentAccountTag(),
        accountBanned: () => this.accountBanInForce() !== undefined,
        onRedeemed: (claim) => {
          this.withdrawablePurchases.record(claim.wpid, this.currentAccountTag());
          void this.renewalFlow.adopt(claim);
        },
      },
      new SealedPendingPurchaseStore(new SafeStorageSecretStore(), () =>
        path.join(app.getPath('userData'), PENDING_PURCHASES_FILE),
      ),
      urls.purchase,
    );

    this.renewalFlow = new RenewalFlow(
      {
        accountTag: () => this.currentAccountTag(),
        accountBan: () => this.accountBanInForce(),
        accountExpiry: () => this.account.accountData?.expiry,
        requestRenew: (body) => this.requestRenew(body),
        requestCancel: async (customerId, renewalToken) => {
          await fetch(`${urls.purchase}v1/checkout/renew`, {
            method: 'DELETE',
            headers: { 'content-type': 'application/json' },
            body: JSON.stringify({ customer_id: customerId, renewal_token: renewalToken }),
          });
        },
        fetchHandoff: (claim) => fetchRenewalHandoff(urls.api, claim),
        trackRenewalPurchase: (claim, accountTag) =>
          this.purchaseFlow.trackExternal(claim, accountTag),
        notifyReminder: () =>
          this.notify(new RenewalReminderNotificationProvider().getSystemNotification()),
        currentPrice: (currency) => fetchRenewalPrice(urls.api, currency),
        notifyUpcoming: (notice) => {
          this.notify(
            new RenewalUpcomingNotificationProvider(notice, this.locale).getSystemNotification(),
          );
          void this.archiveRenewalNotice(notice);
        },
        notifyPriceIncreaseSkipped: (notice) =>
          this.notify(
            new RenewalPriceIncreaseSkippedNotificationProvider(
              notice,
              this.locale,
            ).getSystemNotification(),
          ),
        notifyReceipt: () =>
          this.notify(new RenewalReceiptNotificationProvider().getSystemNotification()),
        notifyActionRequired: () =>
          this.notify(new RenewalActionRequiredNotificationProvider().getSystemNotification()),
        notifyFailure: () =>
          this.notify(new RenewalFailedNotificationProvider().getSystemNotification()),
        notifyDisabled: () =>
          this.notify(new RenewalDisabledNotificationProvider().getSystemNotification()),
        notifyStateChange: (state) =>
          IpcMainEventChannel.account.notifyRenewal?.(this.withRenewalNotices(state)),
      },
      new SafeStorageRenewalStore(),
    );
  }

  public run() {
    installProcessErrorHandlers(process, log);
    setIpcSenderPolicy(
      appPageSenderPolicy({
        indexPath: path.join(import.meta.dirname, 'index.html'),
        devServerUrl:
          process.env.NODE_ENV === 'development' ? process.env.VITE_DEV_SERVER_URL : undefined,
      }),
    );

    // Remove window animations to combat window flickering when opening window. Can be removed when
    // this issue has been resolved: https://github.com/electron/electron/issues/12130
    if (process.platform === 'win32') {
      app.commandLine.appendSwitch('wm-window-animations-disabled');
    }

    if (process.platform === 'darwin') {
      app.commandLine.appendSwitch('disable-geolocation');
    }

    if (process.platform === 'linux') {
      // NOTE: Keep in sync with mocked-utils.ts
      app.commandLine.appendSwitch('gtk-version', '3');
      pairWindowWithDesktopEntry(process.env);
    }

    // Display correct colors regardless of monitor color profile.
    app.commandLine.appendSwitch('force-color-profile', 'srgb');

    this.overrideAppPaths();

    // This ensures that only a single instance is running at the same time.
    if (!app.requestSingleInstanceLock()) {
      app.quit();
      return;
    }

    this.addSecondInstanceEventHandler();
    this.registerForumLoginDeepLink();

    this.initLogging();

    log.verbose(`Chromium sandbox is ${SANDBOX_DISABLED ? 'disabled' : 'enabled'}`);
    if (!SANDBOX_DISABLED) {
      app.enableSandbox();
    }

    log.info(`Running version ${this.version.currentVersion.gui}`);

    if (process.platform === 'win32') {
      app.setAppUserModelId('com.warrenbrowse.vpn');
    }

    // While running in development the watch script triggers a reload of the renderer by sending
    // the signal `SIGUSR2`.
    if (process.env.NODE_ENV === 'development') {
      process.on('SIGUSR2', () => {
        this.userInterface?.reloadWindow();
      });
    }

    this.settings.gui.load();

    const onRenderProcessGone = createRenderProcessGoneHandler({
      recreateWindow: async () => {
        if (!this.userInterface || this.quitInitiated) {
          throw new Error('no window to recreate');
        }
        await this.userInterface.recreateWindow(
          this.account.isLoggedIn(),
          this.tunnelState.tunnelState,
        );
        this.screenProtection.windowRecreated();
      },
      quit: () => app.quit(),
      log,
    });
    app.on('render-process-gone', (_event, _webContents, details) => {
      void onRenderProcessGone(details);
    });
    app.on('child-process-gone', (_event, details) => {
      log.error(
        `Child process of type ${details.type} exited with exit code ${details.exitCode} due to ${details.reason}`,
      );
    });

    app.on('ready', this.onReady);

    app.on('before-quit', this.onBeforeQuit);
    app.on('will-quit', () => {
      log.info('will-quit received');
      this.onQuit();
    });
    app.on('quit', () => {
      log.info('quit received');
      this.onQuit();
    });
  }

  public async performPostUpgradeCheck(): Promise<void> {
    const oldValue = this.isPerformingPostUpgrade;
    this.isPerformingPostUpgrade = await this.daemonRpc.isPerformingPostUpgrade();
    if (this.isPerformingPostUpgrade !== oldValue) {
      IpcMainEventChannel.daemon.notifyIsPerformingPostUpgrade?.(this.isPerformingPostUpgrade);
    }
  }

  public connectTunnel = async (): Promise<void> => {
    if (
      this.tunnelState.allowConnect(
        this.daemonRpc.isConnected,
        this.account.isLoggedIn(),
        accountOutOfTime(this.account.accountData),
      )
    ) {
      this.tunnelState.expectNextTunnelState('connecting');
      await connectHandlingRefusal({
        connect: () => this.daemonRpc.connectTunnel(),
        discardExpectedState: () => this.tunnelState.discardExpectedState(),
        resyncDeviceState: async () => {
          const deviceState = await this.daemonRpc.getDevice();
          this.account.handleDeviceEvent({ type: deviceState.type, deviceState } as DeviceEvent);
        },
      });
    }
  };

  public reconnectTunnel = async (): Promise<void> => {
    if (
      this.tunnelState.allowReconnect(
        this.daemonRpc.isConnected,
        this.account.isLoggedIn(),
        accountOutOfTime(this.account.accountData),
      )
    ) {
      this.tunnelState.expectNextTunnelState('connecting');
      await this.daemonRpc.reconnectTunnel();
    }
  };

  public disconnectTunnel = async (source: DisconnectSource): Promise<void> => {
    if (this.tunnelState.allowDisconnect(this.daemonRpc.isConnected)) {
      this.tunnelState.expectNextTunnelState('disconnecting');
      await this.daemonRpc.disconnectTunnel(source);
    }
  };

  public isLoggedIn = () => this.account.isLoggedIn();

  public disconnectAndQuit = async (source: DisconnectSource) => {
    if (this.daemonRpc.isConnected) {
      try {
        await this.daemonRpc.disconnectTunnel(source);
        log.info('Disconnected the tunnel');
      } catch (e) {
        const error = e as Error;
        log.error(`Failed to disconnect the tunnel: ${error.message}`);
      }
    } else {
      log.info('Cannot close the tunnel because there is no active connection to daemon.');
    }

    app.quit();
  };

  private addSecondInstanceEventHandler() {
    app.on('second-instance', (_event, argv, _workingDirectory) => {
      this.userInterface?.showWindow();
      // Windows/Linux deliver a deep link to the already-running instance as
      // an argv entry on the second launch.
      const deepLink = findForumDeepLinkArg(argv);
      if (deepLink) {
        this.handleForumDeepLink(deepLink);
      }
    });
  }

  // Community-forum deep links: wallet login and attach-logs.
  // Registers the `warren://` scheme and wires the three delivery paths:
  // macOS `open-url`, Windows/Linux argv on the second instance (see above)
  // and on first launch (checked in onReady).
  private registerForumLoginDeepLink() {
    app.setAsDefaultProtocolClient(FORUM_DEEP_LINK_SCHEME);
    app.on('open-url', (event, url) => {
      event.preventDefault();
      this.userInterface?.showWindow();
      this.handleForumDeepLink(url);
    });
  }

  // A forum deep link never acts on its own: each kind surfaces a consent
  // prompt in the renderer (approve/cancel), and only an explicit approval
  // signs and submits (handled via IPC below).
  private handleForumDeepLink(url: string) {
    const login = parseForumLoginUrl(url);
    if (login) {
      this.handleForumLoginDeepLink(login);
      return;
    }
    const attach = parseForumAttachUrl(url);
    if (attach) {
      void this.handleForumAttachDeepLink(attach);
      return;
    }
    log.warn('Ignoring malformed or non-allowlisted forum deep link');
  }

  private handleForumLoginDeepLink(request: IForumLoginRequest) {
    // Buffer first: on a cold start (the deep link launched the app) the
    // renderer does not exist yet, so the push below goes nowhere and the
    // prompt fetches the buffer when it mounts instead.
    this.pendingForumLogin.set(request, Date.now());
    this.userInterface?.showWindow();
    IpcMainEventChannel.forumLogin.notifyRequest?.(request);
  }

  private async handleForumAttachDeepLink(parsed: ParsedForumAttach) {
    // Collect the redacted report up front so the consent prompt can show
    // exactly what would be sent before the user approves anything. A
    // collection failure must NOT swallow the request silently: the prompt
    // still shows (without the preview) and approve retries the collection.
    const reportId = await collectAttachPreview(problemReport.collectLogs, this.loggedInPubkey());
    const request: IForumAttachRequest = { ...parsed, reportId };
    this.pendingForumAttach.set(request, Date.now());
    this.userInterface?.showWindow();
    IpcMainEventChannel.forumAttach.notifyRequest?.(request);
  }

  // Re-reads the report collected at deep-link time (or collects a fresh one
  // if that failed) and gzips it here in main: the renderer never handles the
  // log content, only the report id. The temp report is deleted once sent so
  // the redacted-but-still-sensitive logs do not linger in the OS temp dir.
  private async approveForumAttachRequest(
    request: IForumAttachRequest,
  ): Promise<ForumAttachResult> {
    let logGz: Buffer;
    let usedReportId: string;
    try {
      const report = await resolveApprovedReport(
        request.reportId,
        problemReport.collectLogs,
        this.loggedInPubkey(),
        (id) => fs.promises.readFile(problemReport.getProblemReportPath(id)),
      );
      logGz = gzipSync(report.bytes);
      usedReportId = report.reportId;
    } catch (error) {
      log.error(`Forum attach: could not collect or read the report: ${String(error)}`);
      this.deleteCollectedReport(request.reportId);
      return 'error';
    }
    try {
      return await approveForumAttach(request, this.daemonRpc, logGz);
    } finally {
      this.deleteCollectedReport(usedReportId);
      if (request.reportId && request.reportId !== usedReportId) {
        this.deleteCollectedReport(request.reportId);
      }
    }
  }

  // Best-effort deletion of a collected problem-report temp file. A missing
  // file (already reaped, or never written) is not an error.
  private deleteCollectedReport(reportId: string | undefined) {
    if (!reportId) {
      return;
    }
    fs.promises.unlink(problemReport.getProblemReportPath(reportId)).catch(() => undefined);
  }

  // The in-app report. A send with logs always collects afresh: the
  // report should describe the moment of the send, not the moment the form
  // was opened. The gzip happens here in main; the renderer never handles the
  // log content. A collection that fails sends the description alone, as the
  // Android reporter does, rather than losing the report over its logs.
  private async sendForumReportRequest(form: IForumReportForm): Promise<ForumReportResult> {
    const platform = forumReportPlatform(process.platform);
    if (platform === undefined) {
      log.error('Forum report: no forum platform tag for this operating system');
      return { kind: 'failed', reason: 'build' };
    }
    const facts: ForumReportFacts = {
      platform,
      appVersion: this.version.currentVersion.gui,
      osVersion: desktopOsVersion(process.platform, os.release(), process.arch),
      locale: this.detectLocale(),
    };
    let logGz: Buffer | undefined;
    if (form.includeLogs) {
      let reportId: string | undefined;
      try {
        reportId = await problemReport.collectLogs(this.loggedInPubkey());
        logGz = gzipSync(await fs.promises.readFile(problemReport.getProblemReportPath(reportId)));
      } catch (error) {
        log.error(
          `Forum report: could not collect the problem report, sending the description alone: ${String(error)}`,
        );
      } finally {
        this.deleteCollectedReport(reportId);
      }
    }
    const result = await sendForumReport(form, logGz, facts, this.daemonRpc);
    if (result.kind !== 'created') {
      return result;
    }
    if (result.identity !== undefined) {
      this.adoptForumIdentity(result.identity);
    }
    this.settings.gui.addForumReport({
      topicId: result.topicId,
      summary: forumReportSummary(form.whatHappened),
      createdAt: new Date().toISOString(),
    });
    // The report ends on its topic, already signed in when the broker issued
    // a one-shot link: main opens it because main vouched for it, and the
    // renderer never holds the ticket. Single use, so it is not handed on.
    const { loginUrl, ...created } = result;
    const destination = loginUrl ?? created.topicUrl;
    if (destination !== undefined) {
      try {
        await shell.openExternal(destination);
        return { ...created, openedInBrowser: true };
      } catch {
        log.warn('Forum report: the browser could not be opened on the topic');
      }
    }
    return created;
  }

  // New logs for one of the reports this app filed. Only a topic in that
  // list is accepted: the broker checks the authorship anyway, and the app
  // has no business signing for any other topic.
  private async sendForumReportLogsRequest(topicId: number): Promise<ForumReportLogsResult> {
    if (!this.settings.gui.forumReports.some((record) => record.topicId === topicId)) {
      log.warn('Forum report logs: refused, not a report this app filed');
      return { kind: 'not-author' };
    }
    let reportId: string | undefined;
    let logGz: Buffer;
    try {
      reportId = await problemReport.collectLogs(this.loggedInPubkey());
      logGz = gzipSync(await fs.promises.readFile(problemReport.getProblemReportPath(reportId)));
    } catch (error) {
      log.error(`Forum report logs: could not collect the problem report: ${String(error)}`);
      return { kind: 'collect-failed' };
    } finally {
      this.deleteCollectedReport(reportId);
    }
    return sendForumReportLogs(topicId, logGz, this.daemonRpc);
  }

  // Keeping the collected logs on this machine, which is all the reporter
  // has left once the broker refuses the report: the send collects its own
  // copy and deletes it, so nothing survives the refusal. The person picks
  // the destination; the file written there is a copy, and the temp original
  // is reaped as before. Android hands the same file to the share sheet.
  //
  // **No-log policy**: neither the destination nor the report content is
  // logged, only what happened.
  private async saveCollectedReport(reportId: string | undefined): Promise<ForumReportSaveOutcome> {
    let collected = reportId;
    let collectedHere = false;
    if (collected === undefined) {
      try {
        collected = await problemReport.collectLogs(this.loggedInPubkey());
        collectedHere = true;
      } catch {
        log.error('Forum report: could not collect the report to save');
        return 'failed';
      }
    }
    try {
      const chosen = await this.userInterface?.showSaveDialog({
        defaultPath: path.join(app.getPath('downloads'), reportSaveFileName(new Date())),
        filters: [{ name: 'Log', extensions: ['log'] }],
      });
      if (chosen === undefined || chosen.canceled || chosen.filePath === undefined) {
        return 'cancelled';
      }
      await fs.promises.copyFile(problemReport.getProblemReportPath(collected), chosen.filePath);
      log.info('Forum report: the collected report was saved where the reporter chose');
      return 'saved';
    } catch (error) {
      // Only the class: a filesystem error quotes the path it failed on, and
      // a home directory names its owner.
      const code = (error as NodeJS.ErrnoException).code ?? 'unknown';
      log.error(`Forum report: the report could not be saved (${code})`);
      return 'failed';
    } finally {
      if (collectedHere) {
        this.deleteCollectedReport(collected);
      }
    }
  }

  // A forum identity learnt from any signed exchange (a login, a report)
  // replaces the stored one and re-slots the activity monitor; the same
  // values change nothing.
  private adoptForumIdentity(identity: ForumIdentity) {
    const stored = this.forumIdentityStore.get();
    if (identity.handle !== stored?.handle || identity.notifySlot !== stored?.notifySlot) {
      this.forumIdentityStore.set(identity);
      this.forumActivityMonitor.setSlot(identity.notifySlot);
      IpcMainEventChannel.forumLogin.notifyIdentity?.(identity);
      this.reportForumDigestDemand();
    }
  }

  // Tells the daemon how often the forum digest is worth fetching, from the
  // three facts that decide whether anything here shows it.
  private reportForumDigestDemand() {
    if (!this.daemonRpc.isConnected) {
      return;
    }
    this.forumDigestDemand.update(
      forumDigestDemand({
        notificationsEnabled: this.settings.gui.forumNotifications,
        hasForumAccount: this.forumIdentityStore.get() !== undefined,
        windowVisible: this.userInterface?.isWindowVisible() ?? false,
      }),
    );
  }

  private overrideAppPaths() {
    // This ensures that on Windows the %LOCALAPPDATA% directory is used instead of the %ADDDATA%
    // directory that has roaming contents
    if (process.platform === 'win32') {
      const appDataDir = process.env.LOCALAPPDATA;
      if (appDataDir) {
        const userDataDir = path.join(appDataDir, app.name);
        const logDir = path.join(userDataDir, 'logs');
        // In Electron 16, the `appData` directory must be created explicitly or an error is
        // thrown when creating the singleton lock file.
        fs.mkdirSync(logDir, { recursive: true });
        app.setPath('appData', appDataDir);
        app.setPath('userData', userDataDir);
        app.setPath('logs', logDir);
      } else {
        throw new Error('Missing %LOCALAPPDATA% environment variable');
      }
    } else if (process.platform === 'linux') {
      const userDataDir = app.getPath('userData');
      const logDir = path.join(userDataDir, 'logs');
      fs.mkdirSync(logDir, { recursive: true });
      app.setPath('logs', logDir);
    }
  }

  private initLogging() {
    const mainLogPath = getMainLogPath();
    const rendererLogPath = getRendererLogPath();

    if (process.env.NODE_ENV === 'production') {
      this.rendererLog = new Logger();
      this.rendererLog.addInput(new IpcInput());

      try {
        createLoggingDirectory();
        cleanUpLogDirectory(OLD_LOG_FILES);

        backupLogFile(mainLogPath);
        backupLogFile(rendererLogPath);

        log.addOutput(new FileOutput(LogLevel.verbose, mainLogPath));
        this.rendererLog.addOutput(new FileOutput(LogLevel.verbose, rendererLogPath));
      } catch (e) {
        const error = e as Error;
        console.error('Failed to initialize logging:', error);
      }
    }

    log.addOutput(new ConsoleOutput(LogLevel.debug));
  }

  private onActivate = () => this.userInterface?.showWindow();

  // This is a last try to disconnect and quit gracefully if the app quits without having received
  // the before-quit event.
  private onQuit = () => {
    if (!this.quitInitiated) {
      this.prepareToQuit();
    }
  };

  private onBeforeQuit = (event: Electron.Event) => {
    // NOTE: keep this handler synchronous. Restarting the daemon here (the old
    // `await prepareRestart(true)` FDA branch) tore down the management socket
    // mid-quit, which made the gRPC client reconnect to the relaunching daemon
    // and left the GUI alive-but-disposed: an orphaned, unresponsive tray icon
    // that never quit. The daemon restart belongs to the explicit FDA flow
    // (renderer-triggered), not to every quit. Do NOT reintroduce async work or
    // a daemon restart in before-quit.
    log.info('before-quit received');
    if (this.quitInitiated) {
      event.preventDefault();
    } else {
      this.prepareToQuit();
    }
  };

  private prepareToQuit() {
    this.quitInitiated = true;
    log.info('Quit initiated');

    this.userInterface?.dispose();
    this.notificationController.dispose();
    this.banWatch.dispose();
    void this.mnemonicClipboardGuard.flush();

    // Unsubscribe the event handler
    try {
      if (this.daemonEventListener) {
        this.daemonRpc.unsubscribeDaemonEventListener(this.daemonEventListener);
        log.info('Unsubscribed from the daemon events');
      }
    } catch (e) {
      const error = e as Error;
      log.error(`Failed to unsubscribe from daemon events: ${error.message}`);
    }

    if (this.daemonRpc.isConnected) {
      this.daemonRpc.disconnect();
    }

    this.settings.gui.changelogDisplayedForVersion = this.version.currentVersion.gui;
    for (const logger of [log, this.rendererLog]) {
      try {
        logger?.disposeDisposableOutputs();
      } catch (e) {
        const error = e as Error;
        log.error('Failed to dispose logger:', error);
      }
    }

    log.info('Disposable logging outputs disposed');
    log.info('Quit preparations finished');

    // Watchdog: if the normal Electron quit stalls (e.g. a daemon restart or a
    // lingering gRPC reconnect keeps the event loop alive), force the process to
    // exit so we never leave an orphaned, unresponsive tray icon behind. The
    // timer is unref'd so it never keeps an otherwise-clean quit alive.
    setTimeout(() => app.exit(0), 2000).unref();
  }

  private withRenewalNotices(state: RenewalUiState | undefined): RenewalUiState | undefined {
    return state && { ...state, notices: this.renewalNotices.list() };
  }

  // The durable half of a pre-renewal notice: the same text, printed to a PDF
  // the user keeps (GEO 111/2011 art. 50). A failure is logged and the
  // notification still stands; the next notice is archived as usual.
  private async archiveRenewalNotice(notice: RenewalNotice): Promise<void> {
    const html = renewalNoticeHtml(renewalNoticeDocument(notice, this.locale));
    const window = new BrowserWindow({
      show: false,
      webPreferences: { javascript: false, sandbox: true },
    });
    try {
      await window.loadURL(`data:text/html;charset=utf-8,${encodeURIComponent(html)}`);
      const pdf = await window.webContents.printToPDF({});
      await this.renewalNotices.save(notice, pdf);
      IpcMainEventChannel.account.notifyRenewal?.(
        this.withRenewalNotices(this.renewalFlow.uiState),
      );
    } catch (e) {
      log.error(`Could not archive the renewal notice: ${(e as Error).message}`);
    } finally {
      window.destroy();
    }
  }

  private detectLocale(): string {
    const preferredLocale = this.settings.gui.preferredLocale;
    if (preferredLocale === SYSTEM_PREFERRED_LOCALE_KEY) {
      return app.getLocale();
    } else {
      return preferredLocale;
    }
  }

  private onReady = async () => {
    app.on('activate', this.onActivate);
    powerMonitor.on('suspend', this.onSuspend);
    powerMonitor.on('resume', this.onResume);

    // Windows/Linux cold start: a deep link that launched the app arrives as a
    // process argument. macOS delivers it through `open-url` instead.
    const initialDeepLink = findForumDeepLinkArg(process.argv);
    if (initialDeepLink) {
      this.handleForumDeepLink(initialDeepLink);
    }

    // Disable built-in DNS resolver.
    app.configureHostResolver({
      enableBuiltInResolver: false,
      secureDnsMode: 'off',
      secureDnsServers: [],
    });

    // There's no option that prevents Electron from fetching spellcheck dictionaries from
    // Chromium's CDN and passing a non-resolving URL is the only known way to prevent it from
    // fetching.  https://github.com/electron/electron/issues/22995
    session.defaultSession.setSpellCheckerDictionaryDownloadURL('https://00.00/');

    // Blocks scripts in the renderer process from asking for any permission.
    this.blockPermissionRequests();
    // Blocks any http(s) and file requests that aren't supposed to happen.
    this.blockRequests();
    // Blocks navigation and window.open since it's not needed.
    this.blockNavigationAndWindowOpen();

    this.updateCurrentLocale();

    // After `ready`, the first moment the keychain can open the sealed store.
    this.purchaseFlow.forgetExpired();

    // Before the daemon connects, so the first digest it pushes is already
    // matched against the right slot.
    this.forumActivityMonitor.setEnabled(this.settings.gui.forumNotifications);
    this.forumActivityMonitor.setSlot(this.forumIdentityStore.get()?.notifySlot ?? null);

    // Load split tunneling before connecting to the daemon to make sure that it is initialized
    // before first daemon connected event is handled.
    await this.loadSplitTunneling();

    this.connectToDaemon();

    if (process.platform === 'darwin') {
      await this.updateMacOsScrollbarVisibility();
      systemPreferences.subscribeNotification('AppleShowScrollBarsSettingChanged', async () => {
        await this.updateMacOsScrollbarVisibility();
      });

      await this.checkMacOsLaunchDaemon();
    }

    this.userInterface = new UserInterface(
      this,
      this.daemonRpc,
      SANDBOX_DISABLED,
      CommandLineOptions.disableResetNavigation.match,
    );

    this.tunnelStateExpectation = new Expectation(async () => {
      this.userInterface?.createTrayIconController(
        this.tunnelState.tunnelState,
        this.settings.gui.monochromaticIcon,
        this.notificationController.notificationIconState.show,
      );
      await this.userInterface?.updateTrayTheme();

      this.userInterface?.updateTray(this.account.isLoggedIn(), this.tunnelState.tunnelState);

      if (process.platform === 'win32') {
        nativeTheme.on('updated', async () => {
          if (this.settings.gui.monochromaticIcon) {
            await this.userInterface?.updateTrayTheme();
          }
        });
      }
    });

    this.registerIpcListeners();

    if (this.shouldShowWindowOnStart() || process.env.NODE_ENV === 'development') {
      this.userInterface.showWindow();
    }

    // For some reason playwright hangs on Linux if we call `window.setIcon`. Since the icon isn't
    // needed for the tests this block has been disabled when running e2e tests.
    if (process.platform === 'linux' && process.env.CI !== 'e2e') {
      try {
        const icon = await findIconPath('warren-vpn', ['png']);
        if (icon) {
          this.userInterface.setWindowIcon(icon);
        }
      } catch (e) {
        const error = e as Error;
        log.error('Failed to set window icon:', error.message);
      }
    }

    await this.userInterface.initializeWindow(
      this.account.isLoggedIn(),
      this.tunnelState.tunnelState,
    );
  };

  private loadSplitTunneling = async () => {
    // Only import split tunneling library on correct OS.
    if (process.platform === 'linux') {
      this.linuxSplitTunneling = await loadOptionalModule(
        'Split tunneling',
        () => import('./linux-split-tunneling'),
      );
    } else if (process.platform === 'win32') {
      // windows-split-tunneling loads the windows-utils native module.
      const module = await loadOptionalModule(
        'Split tunneling app list',
        () => import('./windows-split-tunneling'),
      );
      if (module) {
        this.splitTunneling = new module.WindowsSplitTunnelingAppListRetriever();
      }
    } else if (process.platform === 'darwin') {
      const module = await loadOptionalModule(
        'Split tunneling app list',
        () => import('./macos-split-tunneling'),
      );
      if (module) {
        this.splitTunneling = new module.MacOsSplitTunnelingAppListRetriever();
      }
    }
  };

  // The app-list retriever only exists on macOS/Windows. Linux uses the
  // separate `linuxSplitTunneling` module and never calls the shared
  // `splitTunneling.*` channels, so reaching this on Linux is a bug:
  // fail loudly instead of dereferencing undefined.
  private get splitTunnelingApi(): ISplitTunnelingAppListRetriever {
    if (!this.splitTunneling) {
      throw new Error('Split tunneling app-list API is unavailable on this platform');
    }
    return this.splitTunneling;
  }

  private onSuspend = () => {
    log.info('Suspend event received, disconnecting from daemon');
    if (this.daemonEventListener) {
      this.daemonRpc.unsubscribeDaemonEventListener(this.daemonEventListener);
    }

    const wasConnected = this.daemonRpc.isConnected;
    IpcMainEventChannel.navigation.notifyReset?.();
    this.daemonRpc.disconnect();
    this.onDaemonDisconnected(wasConnected, undefined, true);
  };

  private onResume = () => {
    log.info('Resume event received, connecting to daemon');
    this.daemonRpc.reopen(
      new ConnectionObserver(this.onDaemonConnected, this.onDaemonDisconnected),
    );
    this.connectToDaemon();
  };

  private onDaemonConnected = async () => {
    const firstDaemonConnection = this.beforeFirstDaemonConnection;
    this.beforeFirstDaemonConnection = false;

    log.info('Connected to the daemon');

    this.notificationController.closeNotificationsInCategory(
      SystemNotificationCategory.tunnelState,
    );

    // subscribe to events
    try {
      this.daemonEventListener = this.subscribeEvents();
    } catch (e) {
      const error = e as Error;
      log.error(`Failed to subscribe: ${error.message}`);

      return this.handleBootstrapError(error);
    }

    // subscribe to app upgrade events
    try {
      this.daemonAppUpgradeEventListener = this.appUpgrade.subscribeEvents();
    } catch (e) {
      const error = e as Error;
      log.error(`Failed to subscribe to app upgrade events: ${error.message}`);

      return this.handleBootstrapError(error);
    }

    // Subscribe to Warren live status. The stream is best-effort; a
    // failing subscribe (older daemon without the rpc, network blip,
    // etc.) must not block the rest of the bootstrap, so we only log
    // and continue.
    try {
      this.warrenStatusListener = this.subscribeWarrenStatusEvents();
    } catch (e) {
      const error = e as Error;
      log.warn(`Failed to subscribe to Warren status events: ${error.message}`);
    }
    this.reportForumDigestDemand();

    // The ports seen by the previous GUI process are the baseline of the
    // first snapshot, so a port the daemon got at boot, before this process
    // started, is announced and written into the torrent client.
    if (!this.seenPortsLoaded) {
      this.seenPortsLoaded = true;
      this.portForwardingWatcher = new PortForwardingWatcher(
        await readSeenPorts(app.getPath('userData')),
      );
    }

    // Subscribe to NAT-PMP refresh-loop status. Same best-effort
    // policy as warrenStatus: failure must not block the bootstrap.
    try {
      this.natPmpStatusListener = this.subscribeNatPmpStatusEvents();
    } catch (e) {
      const error = e as Error;
      log.warn(`Failed to subscribe to NAT-PMP status events: ${error.message}`);
    }

    if (firstDaemonConnection) {
      // check if daemon is performing post upgrade tasks the first time it's connected to
      try {
        await this.performPostUpgradeCheck();
      } catch (e) {
        const error = e as Error;
        log.error(`Failed to check if daemon is performing post upgrade tasks: ${error.message}`);

        return this.handleBootstrapError(error);
      }
    }

    // fetch account history
    try {
      this.account.setAccountHistory(await this.daemonRpc.getAccountHistory());
    } catch (e) {
      const error = e as Error;
      log.error(`Failed to fetch the account history: ${error.message}`);

      return this.handleBootstrapError(error);
    }

    // fetch split tunneling support status
    try {
      if (
        process.platform === 'linux' ||
        process.platform === 'win32' ||
        process.platform === 'darwin'
      ) {
        // On macOS the daemon answers false for an unsigned build (a Full
        // Disk Access grant would not survive an update) and for macOS older
        // than 13; Full Disk Access itself is asked separately, through
        // `needFullDiskPermissions`.
        this.splitTunnelingSupported = await this.daemonRpc.splitTunnelIsSupported();
      } else {
        this.splitTunnelingSupported = true;
      }
      IpcMainEventChannel.splitTunneling.notifyIsSupported?.(this.splitTunnelingSupported);
    } catch (e) {
      const error = e as Error;
      log.error(`Failed to fetch if split tunneling is supported: ${error.message}`);

      return this.handleBootstrapError(error);
    }

    // fetch the tunnel state
    try {
      this.handleNewTunnelState(await this.daemonRpc.getState());
    } catch (e) {
      const error = e as Error;
      log.error(`Failed to fetch the tunnel state: ${error.message}`);

      return this.handleBootstrapError(error);
    }

    // fetch device
    try {
      const deviceState = await this.daemonRpc.getDevice();
      this.account.handleDeviceEvent({ type: deviceState.type, deviceState } as DeviceEvent);
    } catch (e) {
      const error = e as Error;
      log.error(`Failed to fetch device: ${error.message}`);

      return this.handleBootstrapError(error);
    }

    // fetch settings
    try {
      this.setSettings(await this.daemonRpc.getSettings());
    } catch (e) {
      const error = e as Error;
      log.error(`Failed to fetch settings: ${error.message}`);

      return this.handleBootstrapError(error);
    }

    // A daemon without app routing answers UNIMPLEMENTED: no route, no fault.
    try {
      this.setAppRouteStatus(await this.daemonRpc.getAppRouteStatus());
    } catch (e) {
      const error = e as Error;
      log.warn(`Failed to fetch the app route status: ${error.message}`);
    }

    // fetch current api access method
    try {
      this.currentApiAccessMethod = await this.daemonRpc.getCurrentApiAccessMethod();
      IpcMainEventChannel.settings.notifyApiAccessMethodSettingChange?.(
        this.currentApiAccessMethod,
      );
    } catch (e) {
      const error = e as Error;
      log.error(`Failed to fetch settings: ${error.message}`);

      return this.handleBootstrapError(error);
    }

    if (this.tunnelStateExpectation) {
      this.tunnelStateExpectation.fulfill();
    }

    // fetch relays
    try {
      this.setRelayList(await this.daemonRpc.getRelayLocations());
    } catch (e) {
      const error = e as Error;
      log.error(`Failed to fetch relay locations: ${error.message}`);

      return this.handleBootstrapError(error);
    }

    // fetch the daemon's version
    try {
      this.version.setDaemonVersion(await this.daemonRpc.getCurrentVersion());
    } catch (e) {
      const error = e as Error;
      log.error(`Failed to fetch the daemon's version: ${error.message}`);

      return this.handleBootstrapError(error);
    }

    // fetch the latest version info in background
    if (!UPDATE_NOTIFICATION_DISABLED) {
      void this.version.fetchLatestVersion();
    }

    // reset the reconnect backoff when connection established.
    this.reconnectBackoff.reset();
    this.setDaemonAccessRefusal(null);

    // notify renderer, this.daemonRpc.isConnected could have changed if the daemon disconnected
    // again before this if-statement is reached.
    if (this.daemonRpc.isConnected) {
      IpcMainEventChannel.daemon.notifyConnected?.();
    }

    if (firstDaemonConnection) {
      void this.autoConnect();
    }

    // show window when account is not set
    if (!this.account.isLoggedIn()) {
      this.userInterface?.showWindow();
    }
  };

  private onDaemonDisconnected = (wasConnected: boolean, error?: Error, planned?: boolean) => {
    clearTimeout(this.daemonAccessRetry);
    this.daemonAccessRetry = undefined;
    this.forumDigestDemand.reset();
    if (this.daemonEventListener) {
      this.daemonRpc.unsubscribeDaemonEventListener(this.daemonEventListener);
    }
    if (this.daemonAppUpgradeEventListener) {
      this.daemonRpc.unsubscribeAppUpgradeEventListener(this.daemonAppUpgradeEventListener);
    }
    if (this.warrenStatusListener) {
      this.daemonRpc.unsubscribeWarrenStatusListener(this.warrenStatusListener);
    }
    if (this.natPmpStatusListener) {
      this.daemonRpc.unsubscribeNatPmpStatusListener(this.natPmpStatusListener);
    }
    // Reset all listeners because they are going to be invalidated
    // on disconnect.
    this.daemonEventListener = undefined;
    this.daemonAppUpgradeEventListener = undefined;
    this.warrenStatusListener = undefined;
    this.natPmpStatusListener = undefined;
    this.portForwardingWatcher.reset();
    this.torrentClientSync.reset();

    this.notificationController.closeNotificationsInCategory(
      SystemNotificationCategory.tunnelState,
    );

    if (this.tunnelState.tunnelState.state !== 'disconnected' && !planned) {
      this.notificationController.notifyDaemonDisconnected(
        this.userInterface?.isWindowVisible() ?? false,
        this.settings.gui.enableSystemNotifications,
      );
    }

    this.tunnelState.resetFallback();

    if (wasConnected) {
      // update the tray icon to indicate that the computer is not secure anymore
      this.userInterface?.updateTray(false, {
        state: 'disconnected',
        lockedDown: this.settings.lockdownMode,
      });

      // notify renderer process
      IpcMainEventChannel.daemon.notifyDisconnected?.();
    }

    // recover connection on error
    if (error) {
      if (wasConnected) {
        log.error(`Lost connection to daemon: ${error.message}`);
      } else {
        log.error(`Failed to connect to daemon: ${error.message}`);
      }
    } else {
      log.info('Disconnected from the daemon');
    }
    if (process.platform === 'darwin') {
      void this.checkMacOsLaunchDaemon();
    }
  };

  private connectToDaemon() {
    void this.daemonRpc
      .connect()
      .catch((error) => log.error(`Unable to connect to daemon: ${error.message}`));
  }

  private handleBootstrapError(error?: Error) {
    const refusal = daemonAccessRefusal(error);
    if (refusal !== null) {
      log.info(`The daemon refuses this account (${refusal}); asking again in a minute`);
      this.setDaemonAccessRefusal(refusal);
      this.scheduleDaemonAccessRetry();
    }

    // Unsubscribe from daemon, app upgrade, and Warren status events
    // when encountering errors during initial data retrieval.
    if (this.daemonEventListener) {
      this.daemonRpc.unsubscribeDaemonEventListener(this.daemonEventListener);
    }

    if (this.daemonAppUpgradeEventListener) {
      this.daemonRpc.unsubscribeAppUpgradeEventListener(this.daemonAppUpgradeEventListener);
    }

    if (this.warrenStatusListener) {
      this.daemonRpc.unsubscribeWarrenStatusListener(this.warrenStatusListener);
    }

    if (this.natPmpStatusListener) {
      this.daemonRpc.unsubscribeNatPmpStatusListener(this.natPmpStatusListener);
      this.portForwardingWatcher.reset();
      this.torrentClientSync.reset();
    }
  }

  private setDaemonAccessRefusal(refusal: DaemonAccessRefusal | null) {
    if (this.daemonAccessRefusal !== refusal) {
      this.daemonAccessRefusal = refusal;
      IpcMainEventChannel.daemon.notifyAccessRefusal?.(refusal);
    }
  }

  // The refusal lasts until the ownership changes, which only the owner or an
  // administrator can do, so a slow retry is enough to notice it.
  private scheduleDaemonAccessRetry() {
    clearTimeout(this.daemonAccessRetry);
    this.daemonAccessRetry = setTimeout(() => {
      this.daemonAccessRetry = undefined;
      if (this.daemonRpc.isConnected && this.daemonAccessRefusal !== null) {
        void this.onDaemonConnected();
      }
    }, DAEMON_ACCESS_RETRY_MS);
  }

  private subscribeEvents(): SubscriptionListener<DaemonEvent> {
    const daemonEventListener = new SubscriptionListener(
      (daemonEvent: DaemonEvent) => {
        if ('tunnelState' in daemonEvent) {
          this.handleNewTunnelState(daemonEvent.tunnelState);
        } else if ('settings' in daemonEvent) {
          this.setSettings(daemonEvent.settings);
        } else if ('relayList' in daemonEvent) {
          IpcMainEventChannel.relays.notify?.(daemonEvent.relayList);
        } else if ('appVersionInfo' in daemonEvent) {
          this.version.setLatestVersion(daemonEvent.appVersionInfo);
        } else if ('device' in daemonEvent) {
          this.account.handleDeviceEvent(daemonEvent.device);
        } else if ('appRoutes' in daemonEvent) {
          this.setAppRouteStatus(daemonEvent.appRoutes);
        } else if ('accessMethodSetting' in daemonEvent) {
          IpcMainEventChannel.settings.notifyApiAccessMethodSettingChange?.(
            daemonEvent.accessMethodSetting,
          );
        } else if ('newAccountStrike' in daemonEvent) {
          this.handleNewAccountStrike(daemonEvent.newAccountStrike);
        }
      },
      (error: Error) => {
        log.error(`Cannot deserialize the daemon event: ${error.message}`);
      },
    );

    this.daemonRpc.subscribeDaemonEventListener(daemonEventListener);

    return daemonEventListener;
  }

  // A forwarded port was closed after an abuse report and counted against the
  // account. Raised once per strike, and never behind the port-change setting:
  // three of these revoke the account. The torrent client stops following
  // port changes if the closed port was its own, so a re-point never happens
  // without the user having read this.
  private handleNewAccountStrike(notice: WarrenAccountStrikeNotice) {
    this.torrentClientSync.onStrike(notice.strike.port);
    this.notificationController.notifyAccountStrike(
      notice,
      this.locale,
      this.userInterface?.isWindowVisible() ?? false,
      this.settings.gui.enableSystemNotifications,
    );
  }

  // Forwards every WarrenStatus snapshot received from the daemon to
  // the renderer over the `warrenStatus` IPC channel. Errors are
  // logged but do not bring down the rest of the bootstrap because
  // the status stream is purely informational.
  private subscribeWarrenStatusEvents(): SubscriptionListener<WarrenStatus> {
    const listener = new SubscriptionListener(
      (snapshot: WarrenStatus) => {
        this.warrenStatus = snapshot;
        this.banWatch.observe(snapshot.accountStanding);
        // Same document the renderer badges from, so the banner, the tray
        // dot and the bell can never disagree.
        this.forumActivityMonitor.setDigest(snapshot.forumDigest);
        IpcMainEventChannel.warrenStatus.notify?.(snapshot);
      },
      (error: Error) => {
        log.warn(`Cannot deserialize the Warren status event: ${error.message}`);
      },
    );
    this.daemonRpc.subscribeWarrenStatusListener(listener);
    return listener;
  }

  // Forwards every NatPmpStatus snapshot received from the daemon to
  // the renderer over the `natPmpStatus` IPC channel. Same best-effort
  // semantics as subscribeWarrenStatusEvents.
  private subscribeNatPmpStatusEvents(): SubscriptionListener<NatPmpStatus> {
    const listener = new SubscriptionListener(
      (snapshot: NatPmpStatus) => {
        IpcMainEventChannel.natPmpStatus.notify?.(snapshot);
        this.handleNatPmpStatus(snapshot);
      },
      (error: Error) => {
        log.warn(`Cannot deserialize the NAT-PMP status event: ${error.message}`);
      },
    );
    this.daemonRpc.subscribeNatPmpStatusListener(listener);
    return listener;
  }

  // Announces the public ports that changed since the previous snapshot. The
  // first snapshot of a subscription is a baseline and says nothing: the daemon
  // replays its live mappings as soon as the GUI reconnects, and announcing
  // those would name the same port again on every restart.
  private handleNatPmpStatus(snapshot: NatPmpStatus) {
    this.natPmpStatus = snapshot;
    this.natPmpStatusReceivedAt = Date.now();
    this.publishForwardedPortFile();

    const changes = this.portForwardingWatcher.observe(snapshot);
    this.keepSeenPorts();
    for (const change of changes) {
      log.info(
        change.state === 'mapped'
          ? `Port forwarding: rule ${change.internalPort}/${change.protocol} now forwards public port ${change.port}`
          : `Port forwarding: rule ${change.internalPort}/${change.protocol} lost public port ${change.previousPort}`,
      );
    }
    // One call site, two consumers: the toast the user reads and the write
    // into their torrent client come from the same list of changes, so they
    // can never name different ports. The catch-up after it writes the port
    // the rule holds when no change carried it (a GUI started after the grant).
    void this.torrentClientSync
      .onChanges(changes)
      .then(() => this.torrentClientSync.ensureSynced())
      .catch((error: Error) => log.warn(`Cannot update the torrent client: ${error.message}`));

    if (!this.settings.gui.portForwardingNotifications) {
      return;
    }
    for (const change of changes) {
      this.notificationController.notifyPortForwardingChange(
        change,
        this.userInterface?.isWindowVisible() ?? false,
        this.settings.gui.enableSystemNotifications,
      );
    }
  }

  // Keeps the ports this process saw for the next one, only when they changed:
  // every renewal sends a snapshot, and most name the same port.
  private keepSeenPorts() {
    const remembered = this.portForwardingWatcher.remembered();
    const content = serializeSeenPorts(remembered);
    if (content === this.seenPortsContent) {
      return;
    }
    this.seenPortsContent = content;
    void writeSeenPorts(app.getPath('userData'), remembered).catch((error: Error) => {
      this.seenPortsContent = undefined;
      log.warn(`Cannot keep the forwarded ports seen: ${error.message}`);
    });
  }

  // Publishes the granted public ports where a script can watch them, next to
  // the GUI settings. A failure to write is reported and dropped: the file is a
  // convenience, and nothing in the app depends on it.
  private publishForwardedPortFile() {
    const content = renderForwardedPortFile(
      this.natPmpStatus,
      this.tunnelState.tunnelState.state === 'connected',
    );
    void this.forwardedPortFile
      .publish(app.getPath('userData'), content)
      .catch((error: Error) =>
        log.warn(`Cannot publish the forwarded port file: ${error.message}`),
      );
  }

  private setSettings(newSettings: ISettings) {
    const oldSettings = this.settings;
    this.settings.handleNewSettings(newSettings);

    this.userInterface?.updateTray(this.account.isLoggedIn(), this.tunnelState.tunnelState);

    if (oldSettings.showBetaReleases !== newSettings.showBetaReleases) {
      this.version.setLatestVersion(this.version.upgradeVersion);
    }

    IpcMainEventChannel.settings.notify?.(newSettings);

    void this.updateSplitTunnelingApplications(newSettings.splitTunnel.appsList);
    void this.updateAppRoutingApplications(newSettings.appRouting);
  }

  private setAppRouteStatus(statuses: AppRouteStatus[]) {
    this.appRouteStatus = statuses;
    IpcMainEventChannel.appRouting.notifyRoutes?.(statuses);
  }

  private getLinuxPathBasedApplications(updateCache = false) {
    if (updateCache || this.linuxPathBasedApplications === undefined) {
      this.linuxPathBasedApplications = this.linuxSplitTunneling!.getPathBasedApplications(
        this.locale,
      );
    }
    return this.linuxPathBasedApplications;
  }

  private async updateAppRoutingApplications(appRouting: AppRoutingSettings): Promise<void> {
    // Every app a rule of the view can name, the bypassing ones included.
    const paths = [
      ...new Set([
        ...(this.linuxSplitTunneling ? [] : appRouting.excludedApps),
        ...appRouting.includedApps,
        ...appRouting.appExits.map((entry) => entry.app),
        ...appRouting.lockedApps,
      ]),
    ];

    let applications: ISplitTunnelingApplication[] = [];
    try {
      if (paths.length === 0) {
        applications = [];
      } else if (this.splitTunneling) {
        ({ applications } = await this.splitTunneling.getMetadataForApplications(paths));
      } else if (this.linuxSplitTunneling) {
        const known = await this.getLinuxPathBasedApplications();
        applications = paths.map(
          (appPath) =>
            known.find((application) => application.absolutepath === appPath) ?? {
              absolutepath: appPath,
              name: path.basename(appPath),
              deletable: false,
            },
        );
      }
    } catch {
      // The message can name an app's path, which here is tied to an exit.
      log.warn('Failed to read the routed applications');
      return;
    }

    this.appRoutingApplications = applications;
    IpcMainEventChannel.appRouting.notifyApplications?.(applications);
  }

  // An app picked with the file dialog is resolved to the executable the
  // daemon matches, and remembered so it stays in the app list.
  private async resolveRoutedApplication(
    application: ISplitTunnelingApplication | string,
  ): Promise<string> {
    if (typeof application !== 'string') {
      return application.absolutepath;
    }
    if (this.linuxSplitTunneling) {
      return this.linuxSplitTunneling.resolveExecutablePath(application);
    }
    const executablePath = await this.splitTunnelingApi.resolveExecutablePath(application);
    this.settings.gui.addBrowsedForSplitTunnelingApplications(executablePath);
    await this.splitTunnelingApi.addApplicationPathToCache(application);
    return executablePath;
  }

  private handleNewTunnelState(newState: TunnelState) {
    this.tunnelState.handleNewTunnelState(newState);
  }

  private setRelayList(relayList: IRelayListWithEndpointData) {
    this.relayList = relayList;
    IpcMainEventChannel.relays.notify?.(relayList);
  }

  private async updateSplitTunnelingApplications(appList: string[]): Promise<void> {
    if (this.splitTunneling) {
      const { applications } = await this.splitTunneling.getMetadataForApplications(appList);
      this.splitTunnelingApplications = applications;

      IpcMainEventChannel.splitTunneling.notify?.(applications);
    }
  }

  private registerIpcListeners() {
    IpcMainEventChannel.state.handleGet(() => ({
      isConnected: this.daemonRpc.isConnected,
      autoStart: getOpenAtLogin(),
      accountData: this.account.accountData,
      betaGrantPending: this.account.betaGrantPending,
      accountHistory: this.account.accountHistory,
      tunnelState: this.tunnelState.tunnelState,
      settings: this.settings.all,
      isPerformingPostUpgrade: this.isPerformingPostUpgrade,
      daemonAllowed: this.daemonAllowed,
      daemonAccessRefusal: this.daemonAccessRefusal,
      deviceState: this.account.deviceState,
      relayList: this.relayList,
      currentVersion: this.version.currentVersion,
      upgradeVersion: this.version.upgradeVersion,
      guiSettings: guiSettingsForRenderer(this.settings.gui.state),
      translations: this.translations,
      splitTunnelingApplications: this.splitTunnelingApplications,
      splitTunnelingSupported: this.splitTunnelingSupported,
      appRouteStatus: this.appRouteStatus,
      appRoutingApplications: this.appRoutingApplications,
      macOsScrollbarVisibility: this.macOsScrollbarVisibility,
      purchaseInFlight: this.purchaseFlow.polling,
      changelog: this.changelog ?? [],
      navigationHistory: this.navigationHistory,
      currentApiAccessMethod: this.currentApiAccessMethod,
      isMacOs13OrNewer: isMacOs13OrNewer(),
      forumIdentity: this.forumIdentityStore.get(),
      forumUnread: this.forumUnread,
      warrenStatus: this.warrenStatus,
      natPmpStatus:
        this.natPmpStatus === undefined
          ? undefined
          : { status: this.natPmpStatus, receivedAt: this.natPmpStatusReceivedAt },
      torrentClient: this.torrentClientConfig.publicConfig(),
      torrentClientStatus: this.torrentClientStatus,
    }));

    IpcMainEventChannel.torrentClient.handleSetConfig((update) => {
      const result = this.torrentClientConfig.update(update);
      if (!isTorrentClientConfigError(result)) {
        this.torrentClientSync.refresh();
      }
      return Promise.resolve(result);
    });
    IpcMainEventChannel.torrentClient.handleTestConnection(() =>
      this.torrentClientSync.testConnection(),
    );
    IpcMainEventChannel.torrentClient.handleApplyNow(() => this.torrentClientSync.applyNow());

    IpcMainEventChannel.tunnel.handleConnect(this.connectTunnel);
    IpcMainEventChannel.tunnel.handleReconnect(this.reconnectTunnel);
    IpcMainEventChannel.tunnel.handleDisconnect((source) => this.disconnectTunnel(source));

    IpcMainEventChannel.guiSettings.handleSetPreferredLocale((locale: string) => {
      this.settings.gui.preferredLocale = locale;
      this.updateCurrentLocale();
      return Promise.resolve({
        translations: this.translations,
        changelog: this.changelog ?? [],
      });
    });

    IpcMainEventChannel.linuxSplitTunneling.handleGetApplications(() => {
      return this.linuxSplitTunneling!.getApplications(this.locale);
    });
    IpcMainEventChannel.splitTunneling.handleGetApplications((updateCaches: boolean) => {
      return this.splitTunnelingApi.getApplications(updateCaches);
    });
    IpcMainEventChannel.linuxSplitTunneling.handleLaunchApplication((application) => {
      return this.linuxSplitTunneling!.launchApplication(application);
    });

    IpcMainEventChannel.splitTunneling.handleSetState((enabled) => {
      return this.daemonRpc.setSplitTunnelingState(enabled);
    });
    IpcMainEventChannel.splitTunneling.handleAddApplication(async (application) => {
      // If the applications is a string (path) it's an application picked with the file picker
      // that we want to add to the list of additional applications.
      if (typeof application === 'string') {
        let executablePath;
        try {
          executablePath = await this.splitTunnelingApi.resolveExecutablePath(application);
        } catch {
          return;
        }
        this.settings.gui.addBrowsedForSplitTunnelingApplications(executablePath);
        await this.splitTunnelingApi.addApplicationPathToCache(application);
        await this.daemonRpc.addSplitTunnelingApplication(executablePath);
      } else {
        await this.daemonRpc.addSplitTunnelingApplication(application.absolutepath);
      }
    });
    IpcMainEventChannel.splitTunneling.handleRemoveApplication((application) => {
      return this.daemonRpc.removeSplitTunnelingApplication(
        typeof application === 'string' ? application : application.absolutepath,
      );
    });
    IpcMainEventChannel.splitTunneling.handleForgetManuallyAddedApplication((application) => {
      this.settings.gui.deleteBrowsedForSplitTunnelingApplications(application.absolutepath);
      this.splitTunnelingApi.removeApplicationFromCache(application);
      return Promise.resolve();
    });
    IpcMainEventChannel.splitTunneling.handleGetSupported(() => {
      return this.daemonRpc.splitTunnelIsSupported();
    });
    IpcMainEventChannel.macOsSplitTunneling.handleNeedFullDiskPermissions(() => {
      return this.daemonRpc.needFullDiskPermissions();
    });
    IpcMainEventChannel.linuxSplitTunneling.handleLaunchIncludedApplication((application) => {
      return this.linuxSplitTunneling!.launchApplication(application, 'warren-include');
    });
    IpcMainEventChannel.linuxSplitTunneling.handleLaunchLockedApplication((application) => {
      return this.linuxSplitTunneling!.launchApplication(application, 'warren-include', [
        '--locked',
      ]);
    });

    IpcMainEventChannel.appRouting.handleGetApplications(async (updateCaches) => {
      if (this.linuxSplitTunneling) {
        const applications = await this.getLinuxPathBasedApplications(updateCaches);
        return { fromCache: !updateCaches, applications };
      }
      return this.splitTunnelingApi.getApplications(updateCaches);
    });
    IpcMainEventChannel.appRouting.handleResolveApplication((application) =>
      this.resolveRoutedApplication(application),
    );
    IpcMainEventChannel.appRouting.handleSetSplitMode((mode) => {
      return this.daemonRpc.setAppSplitMode(mode);
    });
    IpcMainEventChannel.appRouting.handleAddIncludedApp(async (application) => {
      await this.daemonRpc.addIncludedApp(await this.resolveRoutedApplication(application));
    });
    IpcMainEventChannel.appRouting.handleRemoveIncludedApp((application) => {
      return this.daemonRpc.removeIncludedApp(application);
    });
    IpcMainEventChannel.appRouting.handleSetAppExitsEnabled((enabled) => {
      return this.daemonRpc.setAppExitsEnabled(enabled);
    });
    IpcMainEventChannel.appRouting.handleSetAppExit(async ({ application, exit }) => {
      return this.daemonRpc.setAppExit(await this.resolveRoutedApplication(application), exit);
    });
    IpcMainEventChannel.appRouting.handleClearAppExit((application) => {
      return this.daemonRpc.clearAppExit(application);
    });
    IpcMainEventChannel.appRouting.handleAddLockedApp(async (application) => {
      await this.daemonRpc.addLockedApp(await this.resolveRoutedApplication(application));
    });
    IpcMainEventChannel.appRouting.handleRemoveLockedApp((application) => {
      return this.daemonRpc.removeLockedApp(application);
    });

    IpcMainEventChannel.app.handleQuit((source: DisconnectSource) =>
      this.disconnectAndQuit(source),
    );
    IpcMainEventChannel.app.handleOpenUrl(async (url) => {
      if (Object.values(urls).find((allowedUrl) => url.startsWith(allowedUrl))) {
        await shell.openExternal(url);
      }
    });
    IpcMainEventChannel.app.handleOpenAnnouncementUrl(async (url) => {
      const destination = announcementUrlToOpen(url, this.warrenStatus?.announcements);
      if (destination !== undefined) {
        await shell.openExternal(destination);
      }
    });
    IpcMainEventChannel.account.handleBuyCredit(() => {
      const pubkey = this.loggedInPubkey();
      return this.purchaseFlow.start(pubkey ? shortenWarrenPubKey(pubkey) : undefined);
    });
    IpcMainEventChannel.account.handleCheckPendingPurchases(() =>
      this.purchaseFlow.checkPendingNow(true),
    );
    IpcMainEventChannel.account.handleGetRenewalState(() =>
      Promise.resolve(this.withRenewalNotices(this.renewalFlow.uiState)),
    );
    IpcMainEventChannel.account.handleDisableRenewal(() => this.renewalFlow.disable());
    IpcMainEventChannel.account.handleOpenRenewalNotice(async (id) => {
      // Only a file the archive wrote: the id comes from the renderer.
      const file = this.renewalNotices.pathOf(id);
      if (file !== undefined) {
        await shell.openPath(file);
      }
    });

    registerDeviceIpc(IpcMainEventChannel, this.daemonRpc);

    IpcMainEventChannel.account.handleListWithdrawablePurchases(() =>
      Promise.resolve(this.withdrawablePurchases.open(this.currentAccountTag())),
    );
    IpcMainEventChannel.account.handleDeclareWithdrawal(async (request) => {
      // Only a purchase this app redeemed for the account logged in: the
      // wpid comes from the renderer.
      if (!this.withdrawablePurchases.isOpen(request.wpid, this.currentAccountTag())) {
        return { type: 'error', reason: 'not-proven' } as const;
      }
      const result = await this.daemonRpc.declareWithdrawal(request);
      if (result.type === 'declared') {
        this.withdrawablePurchases.markDeclared(request.wpid, result.acknowledgement);
      }
      return result;
    });

    IpcMainEventChannel.app.handleGetPathBaseName((filePath) =>
      Promise.resolve(path.basename(filePath)),
    );
    IpcMainEventChannel.app.handleGetLicenseText(() =>
      Promise.resolve(
        readLicenseText({
          packaged: app.isPackaged,
          resourcesPath: process.resourcesPath,
          appDir: import.meta.dirname,
        }),
      ),
    );
    IpcMainEventChannel.app.handleArmMnemonicClipboardClear((mnemonic) => {
      this.mnemonicClipboardGuard.arm(mnemonic);
      return Promise.resolve();
    });
    IpcMainEventChannel.app.handleMnemonicOnScreen((shown) => {
      if (shown) {
        this.screenProtection.mnemonicShown();
      } else {
        this.screenProtection.mnemonicHidden();
      }
    });

    IpcMainEventChannel.natPmpStatus.handleJudgeHolders(() => {
      void this.daemonRpc.judgeForwardHolders().catch((error: Error) => {
        log.verbose(`Failed to ask for the forwarded ports' holders: ${error.message}`);
      });
    });

    IpcMainEventChannel.navigation.handleSetHistory((history) => {
      this.navigationHistory = history;
    });

    // Forum login: only an explicit user approval signs with the wallet key.
    IpcMainEventChannel.forumLogin.handleGetPending(() =>
      Promise.resolve(this.pendingForumLogin.get(Date.now())),
    );
    // Forum activity panel: a user-initiated read of their own
    // notifications, signed with the wallet key. Never polled.
    IpcMainEventChannel.forumActivity.handleList(async () => {
      const result = await fetchForumNotifications(this.daemonRpc);
      if (result.result === 'ok') {
        // The panel just read the truth. The digest is up to a server
        // refresh plus a client poll behind it, so this is what the badge
        // and the tray dot follow until it catches up.
        this.forumActivityMonitor.setObservedUnread(
          result.notifications.filter((n) => n.unread).length,
        );
      }
      return result;
    });
    IpcMainEventChannel.warrenNetworkStats.handleGet(() => fetchWarrenNetworkStats(this.daemonRpc));
    IpcMainEventChannel.forumActivity.handleMarkSeen(async () => {
      if (await markForumNotificationsSeen(this.daemonRpc)) {
        this.forumActivityMonitor.setObservedUnread(0);
      }
      return this.forumUnread;
    });
    IpcMainEventChannel.forumLogin.handleGetIdentity(() =>
      Promise.resolve(this.forumIdentityStore.get()),
    );
    IpcMainEventChannel.forumLogin.handleApprove(async (request) => {
      const trusted = trustedForumLoginRequest(request, this.pendingForumLogin.get(Date.now()));
      const { result, identity, completion } = await approveForumLogin(request, this.daemonRpc);
      // A transient failure keeps the request buffered so a window reload can
      // retry; any settled outcome must not re-prompt.
      if (result !== 'error') {
        this.pendingForumLogin.clear();
      }
      if (identity !== undefined) {
        this.adoptForumIdentity(identity);
      }
      if (result !== 'approved') {
        return { result };
      }
      const plan = planForumLoginApproval(trusted, completion);
      this.pendingForumHandoff.clear();
      if (plan.onButton !== undefined) {
        this.pendingForumHandoff.set(plan.onButton, Date.now());
      }
      if (plan.openAtOnce !== undefined) {
        void shell.openExternal(plan.openAtOnce).catch(() => {
          // "Show the code" stays on screen. The error is left out: the URL
          // it may quote carries the code and the sid.
          log.warn('Forum login: the browser could not be opened for the handoff');
        });
      }
      if (plan.approval.completion === undefined) {
        // Same reason as the attach flow: the browser is finishing the login,
        // not us.
        this.userInterface?.hideWindow();
      } else {
        this.forumCodeProtection.show();
      }
      return plan.approval;
    });
    IpcMainEventChannel.forumLogin.handleFinishInBrowser(async () => {
      const url = this.pendingForumHandoff.take(Date.now());
      if (url === undefined) {
        return false;
      }
      try {
        await shell.openExternal(url);
        return true;
      } catch {
        log.warn('Forum login: the browser could not be opened for the handoff');
        return false;
      }
    });
    IpcMainEventChannel.forumLogin.handleForgetCompletion(() => {
      this.pendingForumHandoff.clear();
      this.forumCodeProtection.hide();
      return Promise.resolve();
    });
    IpcMainEventChannel.forumLogin.handleCancel((request) => {
      this.pendingForumLogin.clear();
      return cancelForumLogin(request);
    });
    // The sign-in code typed by hand lands on the same consent prompt a deep
    // link raises; main is the boundary that decides what a code stands for.
    IpcMainEventChannel.forumLogin.handleRequestFromCode((typed) => {
      const request = forumLoginRequestFromCode(typed);
      if (request === undefined) {
        return Promise.resolve(false);
      }
      log.info('Forum login: sign-in code accepted, asking for consent');
      this.handleForumLoginDeepLink(request);
      return Promise.resolve(true);
    });

    // Forum attach-logs: only an explicit user approval signs and sends.
    IpcMainEventChannel.forumAttach.handleGetPending(() =>
      Promise.resolve(this.pendingForumAttach.get(Date.now())),
    );
    IpcMainEventChannel.forumAttach.handleApprove(async (request) => {
      const result = await this.approveForumAttachRequest(request);
      // A transient failure keeps the request buffered so a window reload can
      // retry; any settled outcome must not re-prompt.
      if (result !== 'error') {
        this.pendingForumAttach.clear();
      }
      if (result === 'attached') {
        // Step aside: the browser tab that opened this is the one showing the
        // outcome, and it is behind us.
        this.userInterface?.hideWindow();
      }
      return result;
    });
    IpcMainEventChannel.forumAttach.handleCancel((request) => {
      this.pendingForumAttach.clear();
      // Declining the prompt: drop the report collected at deep-link time so
      // it does not linger in the OS temp dir.
      this.deleteCollectedReport(request.reportId);
      return cancelForumAttach(request);
    });

    // Forum in-app report: "View the logs" collects a report the renderer
    // opens by id; the send collects its own and signs through the daemon.
    IpcMainEventChannel.forumReport.handleCollect(async () => {
      try {
        return await problemReport.collectLogs(this.loggedInPubkey());
      } catch (error) {
        log.error(`Forum report: could not collect the problem report: ${String(error)}`);
        return undefined;
      }
    });
    IpcMainEventChannel.forumReport.handleDiscard((reportId) => {
      this.deleteCollectedReport(reportId);
      return Promise.resolve();
    });
    IpcMainEventChannel.forumReport.handleSend((form) => this.sendForumReportRequest(form));
    IpcMainEventChannel.forumReport.handleSave((reportId) => this.saveCollectedReport(reportId));
    IpcMainEventChannel.forumReport.handleSendLogs((topicId) =>
      this.sendForumReportLogsRequest(topicId),
    );

    IpcMainEventChannel.customLists.handleCreateCustomList((name) => {
      return this.daemonRpc.createCustomList(name);
    });
    IpcMainEventChannel.customLists.handleDeleteCustomList((id) => {
      return this.daemonRpc.deleteCustomList(id);
    });
    IpcMainEventChannel.customLists.handleUpdateCustomList((customList) => {
      return this.daemonRpc.updateCustomList(customList);
    });

    IpcMainEventChannel.daemon.handlePrepareRestart((shutdown) => {
      return this.daemonRpc.prepareRestart(shutdown);
    });

    problemReport.registerIpcListeners();
    this.userInterface!.registerIpcListeners();
    this.settings.registerIpcListeners();
    this.account.registerIpcListeners();
    this.appUpgrade.registerIpcListeners();

    if (this.splitTunneling) {
      this.settings.gui.browsedForSplitTunnelingApplications.forEach((application) => {
        void this.splitTunneling!.addApplicationPathToCache(application);
      });
    }
  }

  private async autoConnect() {
    if (process.env.NODE_ENV === 'development') {
      log.info('Skip autoconnect in development');
    } else if (
      this.account.isLoggedIn() &&
      (!this.account.accountData || !hasExpired(this.account.accountData.expiry))
    ) {
      if (this.settings.gui.autoConnect) {
        try {
          log.info('Autoconnect the tunnel');

          await this.daemonRpc.connectTunnel();
        } catch (e) {
          const error = e as Error;
          log.error(`Failed to autoconnect the tunnel: ${error.message}`);
        }
      } else {
        log.info('Skip autoconnect because GUI setting is disabled');
      }
    } else {
      log.info('Skip autoconnect because public key is not set');
    }
  }

  private updateCurrentLocale() {
    this.locale = this.detectLocale();
    // The update notes are translated per language too, and are resolved far
    // from here, in the gRPC conversion layer.
    setChangelogLocale(this.locale);
    // The running version's own notes are a file per language in the package,
    // so they are re-read here rather than once at startup: this also runs when
    // the user picks another language in Settings.
    this.changelog = readChangelog(this.locale);

    log.info(`Detected locale: ${this.locale}`);

    const messagesTranslations = loadTranslations(this.locale, messages);
    const relayLocationsTranslations = loadTranslations(this.locale, relayLocations);

    this.translations = {
      locale: this.locale,
      messages: messagesTranslations,
      relayLocations: relayLocationsTranslations,
    };

    this.userInterface?.updateTray(this.account.isLoggedIn(), this.tunnelState.tunnelState);
  }

  private blockPermissionRequests() {
    session.defaultSession.setPermissionRequestHandler((_webContents, permission, callback) => {
      callback(ALLOWED_PERMISSIONS.includes(permission));
    });
    session.defaultSession.setPermissionCheckHandler((_webContents, permission) =>
      ALLOWED_PERMISSIONS.includes(permission),
    );
  }

  // Since the app frontend never performs any network requests, all requests originating from the
  // renderer process are blocked to protect against the potential threat of malicious third party
  // dependencies. There are a few exceptions which are described further down.
  private blockRequests() {
    session.defaultSession.webRequest.onBeforeRequest((details, callback) => {
      if (this.allowFileAccess(details.url) || this.allowDevelopmentRequest(details.url)) {
        callback({});
      } else {
        log.error(`${details.method} request blocked: ${details.url}`);
        callback({ cancel: true });

        // Throw error in development to notify since this should never happen.
        if (process.env.NODE_ENV === 'development') {
          throw new Error('Web request blocked');
        }
      }
    });
  }

  private allowFileAccess(url: string): boolean {
    const buildDir = path.normalize(path.join(path.resolve(import.meta.dirname), '..', '..'));

    if (url.startsWith('file:')) {
      // Extract the path from the URL
      let filePath = decodeURI(new URL(url).pathname);
      if (process.platform === 'win32') {
        // Windows paths shouldn't start with a '/'
        filePath = filePath.replace(/^\//, '');
      }
      filePath = path.resolve(filePath);

      return !path.relative(buildDir, filePath).includes('..');
    } else {
      return false;
    }
  }

  private allowDevelopmentRequest(url: string): boolean {
    if (process.env.NODE_ENV === 'development') {
      const isViteDevServerRequest = (url: string): boolean => {
        if (process.env.VITE_DEV_SERVER_URL) {
          const viteDevServerUrl = new URL(process.env.VITE_DEV_SERVER_URL);
          const viteDevServerUrlWs = new URL(viteDevServerUrl);
          viteDevServerUrlWs.protocol = 'ws';

          return url.startsWith(viteDevServerUrl.href) || url.startsWith(viteDevServerUrlWs.href);
        }

        return false;
      };

      const isDevtoolsRequest = (url: string): boolean => {
        // Downloading of React and Redux developer tools.
        const devtoolsUrls = [
          'devtools://',
          'chrome-extension://',
          'https://clients2.google.com',
          'https://clients2.googleusercontent.com',
        ];

        return devtoolsUrls.some((devtoolsUrl) => url.startsWith(devtoolsUrl));
      };

      return isViteDevServerRequest(url) || isDevtoolsRequest(url);
    }

    return false;
  }

  // Blocks navigation and window.open since it's not needed.
  private blockNavigationAndWindowOpen() {
    app.on('web-contents-created', (_event, contents) => {
      contents.on('will-navigate', (event) => event.preventDefault());
      contents.setWindowOpenHandler(() => ({ action: 'deny' }));
    });
  }

  private shouldShowWindowOnStart(): boolean {
    return this.settings.gui.unpinnedWindow && !this.settings.gui.startMinimized;
  }

  private checkMacOsLaunchDaemon(): Promise<void> {
    const daemonBin = resolveBin('warren-daemon');
    const args = ['--launch-daemon-status'];
    return new Promise((resolve, _reject) => {
      execFile(daemonBin, args, { windowsHide: true }, (error, stdout, stderr) => {
        if (error) {
          if (error.code === 2) {
            IpcMainEventChannel.daemon.notifyDaemonAllowed?.(false);
            this.daemonAllowed = false;
          } else {
            log.error(
              `Error while checking launch daemon authorization status.
                Status: ${error.code}
                Stdout: ${stdout.toString()}
                Stderr: ${stderr.toString()}`,
            );
          }
        } else {
          IpcMainEventChannel.daemon.notifyDaemonAllowed?.(true);
          this.daemonAllowed = true;
        }
        resolve();
      });
    });
  }

  private async updateMacOsScrollbarVisibility(): Promise<void> {
    const command =
      'defaults read kCFPreferencesAnyApplication AppleShowScrollBars || echo Automatic';
    const { stdout } = await execAsync(command);
    switch (stdout.trim()) {
      case 'WhenScrolling':
        this.macOsScrollbarVisibility = MacOsScrollbarVisibility.whenScrolling;
        break;
      case 'Always':
        this.macOsScrollbarVisibility = MacOsScrollbarVisibility.always;
        break;
      case 'Automatic':
      default:
        this.macOsScrollbarVisibility = MacOsScrollbarVisibility.automatic;
        break;
    }

    IpcMainEventChannel.window.notifyMacOsScrollbarVisibility?.(this.macOsScrollbarVisibility);
  }

  /* eslint-disable @typescript-eslint/member-ordering */
  // NotificationControllerDelagate
  public openApp = () => this.userInterface?.showWindow();
  public openLink = async (url: string) => {
    return shell.openExternal(url);
  };
  public openRoute = (route: RoutePath) => {
    void IpcMainEventChannel.app.notifyOpenRoute?.(route);
  };
  public showNotificationIcon = (value: boolean, reason?: string) =>
    this.userInterface?.showNotificationIcon(value, reason);

  // NotificationSender
  public notify = (notification: SystemNotification) => {
    this.notificationController.notify(
      notification,
      this.userInterface?.isWindowVisible() ?? false,
      this.settings.gui.enableSystemNotifications,
    );
  };
  public closeNotificationsInCategory = (category: SystemNotificationCategory) =>
    this.notificationController.closeNotificationsInCategory(category);

  // ForumActivityMonitorDelegate. The dot is a second, independent input to
  // the tray icon: it outlives any banner and goes out on its own once the
  // digest says the forum has been read, wherever it was read.
  public showForumActivityIndicator = (unread: boolean) =>
    this.notificationController.setForumActivityIndicator(unread);
  public publishUnread = (count: number) => {
    this.forumUnread = count;
    IpcMainEventChannel.forumActivity.notifyUnread?.(count);
  };

  // UserInterfaceDelegate
  public windowVisibilityChanged = () => this.reportForumDigestDemand();
  public dismissActiveNotifications = () =>
    this.notificationController.dismissActiveNotifications();
  public isUnpinnedWindow = () => this.settings.gui.unpinnedWindow;
  public isFirstRunPending = () =>
    this.settings.gui.backupPending || this.settings.gui.onboardingPending;
  public updateAccountData = () => this.account.updateAccountData();

  public checkPendingPurchases = () => {
    void this.purchaseFlow.checkPendingNow();
  };
  public getAccountData = () => this.account.accountData;
  public getVersionInfo = () => this.version.fetchLatestVersion();

  // TunnelStateHandlerDelegate
  public handleTunnelStateUpdate = (tunnelState: TunnelState) => {
    this.userInterface?.updateTray(this.account.isLoggedIn(), tunnelState);

    // A port carried on a down tunnel forwards nothing, so the file empties
    // with the tunnel rather than waiting for the next NAT-PMP snapshot.
    this.publishForwardedPortFile();

    this.notificationController.notifyTunnelState(
      tunnelState,
      this.settings.splitTunnel.enableExclusions && this.settings.splitTunnel.appsList.length > 0,
      this.userInterface?.isWindowVisible() ?? false,
      this.settings.gui.enableSystemNotifications,
      this.splitTunnelingSupported,
      { ban: this.warrenStatus?.accountStanding?.ban ?? null, locale: this.locale },
    );

    IpcMainEventChannel.tunnel.notify?.(tunnelState);

    this.account.handleTunnelState(tunnelState);
    if (this.account.accountData) {
      this.account.detectStaleAccountExpiry(tunnelState);
    }
  };

  // SettingsDelegate
  public handleForumNotificationsChange = (value: boolean) => {
    this.forumActivityMonitor.setEnabled(value);
    this.reportForumDigestDemand();
  };
  public handleMonochromaticIconChange = (value: boolean) =>
    this.userInterface?.setMonochromaticIcon(value) ?? Promise.resolve();
  public handleUnpinnedWindowChange = () =>
    void this.userInterface
      ?.recreateWindow(this.account.isLoggedIn(), this.tunnelState.tunnelState)
      .then(() => this.screenProtection.windowRecreated());

  // AccountDelegate
  public getLocale = () => this.locale;
  public getTunnelState = () => this.tunnelState.tunnelState;
  // Non-reversible tag of the logged-in account, shared by the
  // purchase and renewal flows (never the raw pubkey: everything the
  // flows persist must stay identity-free).
  private currentAccountTag(): string | undefined {
    const pubkey = this.loggedInPubkey();
    return pubkey ? createHash('sha256').update(pubkey).digest('hex').slice(0, 16) : undefined;
  }

  // Monthly merchant-initiated charge through the checkout backend.
  // Statelessly authenticated by the device-held token; the
  // response status maps onto the flow's outcome machine.
  private async requestRenew(body: Record<string, unknown>): Promise<RenewOutcome> {
    const res = await fetch(`${urls.purchase}v1/checkout/renew`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify(body),
    });
    const mapped = renewOutcomeOfHttpStatus(res.status);
    if (mapped !== undefined) {
      return mapped;
    }
    const parsed = (await res.json()) as { status?: string };
    switch (parsed.status) {
      case 'succeeded':
      case 'already_renewed':
      case 'requires_user_action':
      case 'declined':
        return parsed.status;
      default:
        return 'unreachable';
    }
  }

  private accountBanInForce(): WarrenAccountBan | undefined {
    return banInForce(this.warrenStatus?.accountStanding, Date.now());
  }

  private loggedInPubkey(): string | undefined {
    const deviceState = this.account.deviceState;
    return deviceState?.type === 'logged in' ? deviceState.warrenIdentity.pubkey : undefined;
  }

  public onAccountData = () => {
    // The tray's Connect follows the expiry. Linux keeps a built menu rather
    // than building it at each click, so a credit would leave it greyed.
    this.userInterface?.updateTray(this.account.isLoggedIn(), this.tunnelState.tunnelState);

    // Fresh expiry data: re-evaluate the renewal window right away.
    // Without this, sessions shorter than the 6h recheck would never
    // remind nor charge (the expiry is unknown at resume() time).
    this.renewalFlow?.maybeSchedule();
  };

  public onDeviceEvent = () => {
    this.userInterface?.updateTray(this.account.isLoggedIn(), this.tunnelState.tunnelState);

    // Logging out erases the wallet from this device; the handle derived from
    // it is account data and must not survive into the next account.
    if (!this.account.isLoggedIn() && this.forumIdentityStore.get() !== undefined) {
      this.forumIdentityStore.set(undefined);
      this.forumActivityMonitor.setSlot(null);
      IpcMainEventChannel.forumLogin.notifyIdentity?.(undefined);
      this.reportForumDigestDemand();
    }

    if (this.isPerformingPostUpgrade) {
      void this.performPostUpgradeCheck();
    }

    // First login of this run: a purchase persisted by a previous run
    // may have been paid while the app was closed. Redeem it now.
    if (this.account.isLoggedIn() && !this.purchaseFlowResumed) {
      this.purchaseFlowResumed = true;
      this.purchaseFlow.resume();
      this.renewalFlow.resume();
    }
  };
  /* eslint-enable @typescript-eslint/member-ordering */
}

if (CommandLineOptions.help.match) {
  console.log('Warren VPN');
  console.log('Graphical interface for managing the Warren VPN daemon');

  console.log('');
  console.log('OPTIONS:');
  printCommandLineOptions();

  console.log('');
  console.log('USEFUL ELECTRON/CHROMIUM OPTIONS:');
  printElectronOptions();

  process.exit(0);
} else if (CommandLineOptions.version.match) {
  console.log(GUI_VERSION);
  console.log('Electron version:', process.versions.electron);

  process.exit(0);
} else {
  const applicationMain = new ApplicationMain();
  applicationMain.run();
}
