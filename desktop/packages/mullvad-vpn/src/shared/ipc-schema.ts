import { GetTextTranslations } from 'gettext-parser';

import { AppUpgradeError, AppUpgradeEvent } from './app-upgrade';
import { ILinuxSplitTunnelingApplication, ISplitTunnelingApplication } from './application-types';
import { DaemonAccessRefusal } from './daemon-access-refusal';
import {
  AccessMethodExistsError,
  AccessMethodSetting,
  AppRouteStatus,
  AppSplitMode,
  CustomListError,
  CustomProxy,
  DeviceEvent,
  DeviceState,
  DisconnectSource,
  ExitChoice,
  IAccountData,
  IAppVersionInfo,
  ICustomList,
  IDnsOptions,
  IRelayListWithEndpointData,
  ISettings,
  LogoutOutcome,
  LogoutSource,
  NatPmpSettings,
  NatPmpStatus,
  NewAccessMethodSetting,
  NewCustomList,
  RelaySettings,
  TrustNewExitKeyOutcome,
  TunnelState,
  VoucherResponse,
  WarrenCustomExitSettings,
  WarrenMultiHopSettings,
  WarrenPubKey,
  WarrenPubkeyMismatch,
  WarrenStatus,
} from './daemon-rpc-types';
import { DeviceActionResult, DeviceListResult, IDeviceRename } from './devices';
import { ForumAttachResult, IForumAttachRequest } from './forum-attach';
import { ForumIdentity } from './forum-identity';
import { ForumLoginApproval, IForumLoginRequest } from './forum-login';
import { ForumNotificationsResult } from './forum-notifications';
import {
  ForumReportLogsResult,
  ForumReportResult,
  ForumReportSaveOutcome,
  IForumReportForm,
} from './forum-report';
import { IGuiSettingsState } from './gui-settings-state';
import { invoke, invokeSync, notifyRenderer, send } from './ipc-helpers';
import {
  DaemonStatus,
  IChangelog,
  ICurrentAppVersionInfo,
  IHistoryObject,
  IWindowShapeParameters,
} from './ipc-types';
import { LogLevel } from './logging-types';
import { MnemonicImportResult } from './mnemonic-import';
import { WarrenNetworkStatsResult } from './network-stats';
import { RenewalUiState } from './renewal';
import { RoutePath } from './routes';
import { ThemePreference } from './theme';
import {
  ProbeResult,
  TorrentClientConfigResult,
  TorrentClientConfigUpdate,
  TorrentClientError,
  TorrentClientPublicConfig,
  TorrentClientStatus,
} from './torrent-client';
import { WithdrawablePurchase, WithdrawalRequest, WithdrawalResult } from './withdrawal';

interface ILogEntry {
  level: LogLevel;
  message: string;
}

export interface ITranslations {
  locale: string;
  messages?: GetTextTranslations;
  relayLocations?: GetTextTranslations;
}

/**
 * What picking another language hands back to the renderer.
 *
 * The release notes travel with the catalogs because they are not in them: the
 * running version's notes are a separate file per language, read in the main
 * process, so a renderer that only reloaded the catalogs would keep showing
 * what's-new in the previous language until the next start.
 */
export interface ILocaleChange {
  translations: ITranslations;
  changelog: IChangelog;
}

export type LaunchApplicationResult = { success: true } | { error: string };

export enum MacOsScrollbarVisibility {
  always,
  whenScrolling,
  automatic,
}

/** A NAT-PMP status and the wall-clock instant (ms) it arrived from the
 * daemon. */
export interface ReceivedNatPmpStatus {
  status: NatPmpStatus;
  receivedAt: number;
}

export interface IAppStateSnapshot {
  isConnected: boolean;
  autoStart: boolean;
  accountData?: IAccountData;
  // A window recreated while the beta grant of a new wallet is pending reads
  // it here; the push alone would leave it down until the grant ends.
  betaGrantPending: boolean;
  accountHistory?: WarrenPubKey;
  tunnelState: TunnelState;
  settings: ISettings;
  isPerformingPostUpgrade: boolean;
  daemonAllowed?: boolean;
  daemonAccessRefusal: DaemonAccessRefusal | null;
  deviceState?: DeviceState;
  relayList?: IRelayListWithEndpointData;
  currentVersion: ICurrentAppVersionInfo;
  upgradeVersion: IAppVersionInfo;
  guiSettings: IGuiSettingsState;
  translations: ITranslations;
  splitTunnelingApplications?: ISplitTunnelingApplication[];
  // Whether the daemon/platform supports split tunneling at all. Part of
  // the initial snapshot so the renderer has a deterministic value at
  // boot (the `notifyIsSupported` push alone races a window that opens
  // after the daemon already bootstrapped).
  splitTunnelingSupported: boolean;
  // The live state of each per-app exit in force, and the name and icon of
  // every app the app routing settings name. Part of the snapshot so the main
  // screen shows them on first paint.
  appRouteStatus: AppRouteStatus[];
  appRoutingApplications?: ISplitTunnelingApplication[];
  macOsScrollbarVisibility?: MacOsScrollbarVisibility;
  changelog: IChangelog;
  navigationHistory?: IHistoryObject;
  currentApiAccessMethod?: AccessMethodSetting;
  isMacOs13OrNewer: boolean;
  purchaseInFlight: boolean;
  // This wallet's community-forum identity: the public handle and the slot
  // this installation occupies in the broadcast activity digest. Absent until
  // the user has signed in to the forum once, since both are minted server
  // side and the app can compute neither.
  forumIdentity?: ForumIdentity;
  // Unread forum notifications, already matched against this installation's
  // digest slot by the main process.
  forumUnread: number;
  // Latest Warren live status known to the main process. Part of the initial
  // snapshot for the same reason as `splitTunnelingSupported`: the daemon's
  // status stream delivers its current value once, at subscribe time, which
  // happens during the main-process bootstrap and therefore BEFORE the
  // renderer has registered its listener. Fields that keep changing while the
  // app runs (failover count, host offline) self-heal on the next push; a
  // rarely-changing one (a published notice, the network descriptor) would
  // otherwise stay invisible until it next changed, which for a notice can be
  // never.
  warrenStatus?: WarrenStatus;
  // Latest NAT-PMP status known to the main process, with the instant it
  // arrived (the rate-limit countdown anchors to it). Same race as
  // `warrenStatus`, with a worse outcome: the daemon replays its live
  // mappings once at subscribe time, and the next push is the renewal half a
  // lease later, so a window opened after a boot-time grant showed no port
  // until a change of country. Not optional, so the snapshot cannot drop it.
  natPmpStatus: ReceivedNatPmpStatus | undefined;
  // The torrent client the app writes the forwarded port into, as the
  // renderer may see it (no password, only whether one is stored). Part of
  // the initial snapshot because the settings form has to render the saved
  // address and client on first paint, and there is no push that would
  // deliver it otherwise.
  torrentClient: TorrentClientPublicConfig;
  // Where the last push got to. Undefined until something has been pushed or
  // the controller has had a reason to speak.
  torrentClientStatus?: TorrentClientStatus;
}

export type IpcSchema = typeof ipcSchema;

// The different types of requests are:
// * send<ArgumentType>(), which is used for one-way communication from the renderer process to the
//    main process. The main channel will have a property named 'handle<PropertyName>' and the
//    renderer will have a property named the same as the one specified.
// * invoke<ArgumentType, ReturnType>(), which is used for two-way communication from the renderer
//    process to the main process. The naming is the same as `send<A>()`.
// * invokeSync<ArgumentType, ReturnType>(), same as `invoke<A, R>()` but synchronous.
// * notifyRenderer<ArgumentType>(), which is used for one-way communication from the main process
//    to the renderer process. The renderer ipc channel will have a property named
//    `listen<PropertyName>` and the main channel will have a property named `notify<PropertyName>`.
//
// Example:
// const ipc = {
//   groupOfCalls: {
//     first: send<boolean>(),
//     second: request<boolean, number>(),
//     third: requestSync<boolean, number>(),
//     fourth: notifyRenderer<boolean>(),
//   },
// };
//
// createIpcMain(ipc)
//   => {
//     groupOfCalls: {
//       handleFirst: (fn: (arg: boolean) => void) => void,
//       handleSecond: (fn: (arg: boolean) => Promise<number>) => void,
//       handleThird: (fn: (arg: boolean) => number) => void,
//       notifyFourth: (arg: boolean) => void,
//     },
//
// createIpcRenderer(ipc)
//   => {
//     groupOfCalls: {
//       first: (arg: boolean) => void,
//       second: (arg: boolean) => Promise<number>,
//       third: (arg: boolean) => number,
//       listenFourth: (fn: (arg: boolean) => void) => void,
//     },
//   }
export const ipcSchema = {
  state: {
    get: invokeSync<void, IAppStateSnapshot>(),
  },
  window: {
    shape: notifyRenderer<IWindowShapeParameters>(),
    focus: notifyRenderer<boolean>(),
    macOsScrollbarVisibility: notifyRenderer<MacOsScrollbarVisibility>(),
    scaleFactorChange: notifyRenderer<void>(),
  },
  navigation: {
    reset: notifyRenderer<void>(),
    setHistory: send<IHistoryObject>(),
  },
  // Community-forum wallet login. `request` is pushed when a
  // `warren://forum-login` deep link arrives; the renderer shows a consent
  // prompt and calls `approve` or `cancel`. Never a silent external login.
  forumLogin: {
    request: notifyRenderer<IForumLoginRequest>(),
    // A deep link that cold-starts the app fires before the renderer exists;
    // the prompt fetches the buffered request on mount instead.
    getPending: invoke<void, IForumLoginRequest | undefined>(),
    // A bound approval answers with the completion screen: the code, never
    // the handoff URL, which main keeps for `finishInBrowser`.
    approve: invoke<IForumLoginRequest, ForumLoginApproval>(),
    cancel: invoke<IForumLoginRequest, void>(),
    // "Finish in this device's browser" after a typed code: main opens the
    // handoff it kept, once. Answers whether there was one to open.
    finishInBrowser: invoke<void, boolean>(),
    // The completion screen closed: main drops the handoff it kept.
    forgetCompletion: invoke<void, void>(),
    // A sign-in code typed under Settings, the browser-independent way in:
    // main normalises it and, when it is a session id, raises the same
    // `request` push a deep link would. Answers whether it was one.
    requestFromCode: invoke<string, boolean>(),
    // The forum identity of this wallet, known only once the user has signed
    // in to the forum at least once (both values are minted server side).
    // Pushed on change so the account view and the activity bell update
    // without a restart.
    identity: notifyRenderer<ForumIdentity | undefined>(),
    getIdentity: invoke<void, ForumIdentity | undefined>(),
  },
  // Community-forum activity panel. One user-initiated read of
  // the caller's own notifications, signed with the wallet key. Never
  // polled: the header badge comes from the broadcast digest, which asks
  // the server nothing about anybody.
  forumActivity: {
    list: invoke<void, ForumNotificationsResult>(),
    // Marks the caller's own list seen, which is what opening the forum bell
    // does there. Answers the count afterwards so the caller never has to
    // guess it.
    markSeen: invoke<void, number>(),
    // The one unread count the app shows, computed in the main process from
    // the digest and from whatever the app last observed for itself. Pushed
    // rather than derived in the renderer so the bell, the tray dot and the
    // banner cannot drift apart.
    unread: notifyRenderer<number>(),
  },
  // Community-forum attach-logs. `request` is pushed when a
  // `warren://attach-logs` deep link arrives; the renderer shows a consent
  // prompt (with a "view the logs" action backed by problemReport.viewLog)
  // and calls `approve` or `cancel`. Logs are never sent silently.
  forumAttach: {
    request: notifyRenderer<IForumAttachRequest>(),
    getPending: invoke<void, IForumAttachRequest | undefined>(),
    approve: invoke<IForumAttachRequest, ForumAttachResult>(),
    cancel: invoke<IForumAttachRequest, void>(),
  },
  // Community-forum in-app report: the Settings, Support, "Report a
  // problem" form. `collect` writes a redacted problem report for "View the
  // logs" (opened through problemReport.viewLog) and answers its id, or
  // undefined when the collection failed; `discard` deletes one; `send`
  // collects its own fresh report when the form asks for logs, has the daemon
  // sign the body and posts it to the broker; `save` writes a copy of the
  // collected report wherever the person chooses, which is all that is left
  // to them once the broker refuses the report. The renderer never sees the
  // log content, only ids and the outcome.
  forumReport: {
    collect: invoke<void, string | undefined>(),
    discard: invoke<string, void>(),
    send: invoke<IForumReportForm, ForumReportResult>(),
    save: invoke<string | undefined, ForumReportSaveOutcome>(),
    // New logs for one of the reports this app filed (by topic id): main
    // collects a fresh report, the daemon signs, main posts it.
    sendLogs: invoke<number, ForumReportLogsResult>(),
  },
  daemon: {
    isPerformingPostUpgrade: notifyRenderer<boolean>(),
    daemonAllowed: notifyRenderer<boolean>(),
    accessRefusal: notifyRenderer<DaemonAccessRefusal | null>(),
    connected: notifyRenderer<void>(),
    disconnected: notifyRenderer<void>(),
    prepareRestart: send<boolean>(),
    tryStart: send<void>(),
    tryStartEvent: notifyRenderer<DaemonStatus>(),
    unblockNetwork: invoke<void, boolean>(),
  },
  relays: {
    '': notifyRenderer<IRelayListWithEndpointData>(),
  },
  customLists: {
    createCustomList: invoke<NewCustomList, void | CustomListError>(),
    deleteCustomList: invoke<string, void>(),
    updateCustomList: invoke<ICustomList, void | CustomListError>(),
  },
  currentVersion: {
    '': notifyRenderer<ICurrentAppVersionInfo>(),
    displayedChangelog: send<void>(),
  },
  upgradeVersion: {
    '': notifyRenderer<IAppVersionInfo>(),
    dismissedUpgrade: send<string>(),
  },
  app: {
    quit: send<DisconnectSource>(),
    openUrl: invoke<string, void>(),
    // A launch announcement's destination is the operator's own, so it can
    // never be on the fixed `urls` allowlist `openUrl` enforces. It is admitted
    // against the verified announcement snapshot instead
    // (`main/warren-announcement-links`).
    openAnnouncementUrl: invoke<string, void>(),
    openRoute: notifyRenderer<RoutePath>(),
    showOpenDialog: invoke<Electron.OpenDialogOptions, Electron.OpenDialogReturnValue>(),
    showLaunchDaemonSettings: invoke<void, void>(),
    showFullDiskAccessSettings: invoke<void, void>(),
    getPathBaseName: invoke<string, string>(),
    // The GPL text packaged with the app, for the licences screen.
    getLicenseText: invoke<void, string>(),
    // Arms the wipe of the just-copied mnemonic from the system
    // clipboard: a minute later, or when the app quits, main clears the
    // clipboard if it still holds that value. Runs in the main process
    // where Electron's `clipboard` module bypasses the renderer
    // permission handler, which only grants `clipboard-sanitized-write`
    // and so rejects a renderer-side `readText()`.
    armMnemonicClipboardClear: invoke<string, void>(),
    // A screen that shows the recovery phrase mounted (true) or went away
    // (false): main keeps the window out of screen captures meanwhile.
    mnemonicOnScreen: send<boolean>(),
    upgrade: send<void>(),
    upgradeAbort: send<void>(),
    upgradeEvent: notifyRenderer<AppUpgradeEvent>(),
    upgradeError: notifyRenderer<AppUpgradeError>(),
    upgradeInstallerStart: send<void>(),
    getUpgradeCacheDir: invoke<void, string>(),
  },
  tunnel: {
    '': notifyRenderer<TunnelState>(),
    connect: invoke<void, void>(),
    disconnect: invoke<DisconnectSource, void>(),
    reconnect: invoke<void, void>(),
  },
  // Warren live status (auto-reconnect counter + age, obfuscation
  // indicator). The main process subscribes to the daemon
  // WarrenStatusUpdates push stream and forwards every snapshot via
  // this channel; the renderer dispatches it into the redux store.
  warrenStatus: {
    '': notifyRenderer<WarrenStatus>(),
  },
  // Public network transparency snapshot. Asked by a
  // visible surface only, once per window; the daemon caches per window.
  warrenNetworkStats: {
    get: invoke<void, WarrenNetworkStatsResult>(),
  },
  // NAT-PMP port-forwarding live status. Same pattern as
  // `warrenStatus`: main subscribes to the daemon NatPmpStatusUpdates
  // stream, forwards each snapshot via this channel, renderer
  // dispatches into the redux store, and the port-forwarding settings
  // view rerenders with the current port + countdown.
  natPmpStatus: {
    '': notifyRenderer<NatPmpStatus>(),
    // The port forwarding view opened: who holds the forwarded ports is
    // judged again, which no event of the host tells the daemon.
    judgeHolders: send<void>(),
  },
  // Torrent client integration: the app writes the forwarded public port
  // into the user's torrent client over that client's own web API, and
  // keeps it there whenever the exit moves the grant. `''` pushes every
  // state change of that work; the three calls are the settings form's.
  torrentClient: {
    '': notifyRenderer<TorrentClientStatus>(),
    // Answers the stored configuration as the renderer may see it, or the
    // reason it was refused (a machine with no real encryption cannot be
    // asked to keep a password).
    setConfig: invoke<TorrentClientConfigUpdate, TorrentClientConfigResult>(),
    // Asks the client who it is and what it listens on. Writes nothing.
    testConnection: invoke<void, ProbeResult | TorrentClientError>(),
    // Writes the port the linked rule holds right now, on the user's
    // command, rather than waiting for the exit to move it.
    applyNow: invoke<void, TorrentClientStatus>(),
  },
  settings: {
    '': notifyRenderer<ISettings>(),
    apiAccessMethodSettingChange: notifyRenderer<AccessMethodSetting>(),
    setAllowLan: invoke<boolean, void>(),
    // `undefined` resets the list to the built-in private ranges.
    setLanNetworks: invoke<string[] | undefined, void>(),
    // Persistent warren-api URL (empty string = unset). Daemon restart
    // required to apply.
    // Client-side bandwidth ceiling in bits per second (undefined =
    // unlimited). Applies to a live tunnel without a reconnect.
    setWarrenMaxRateBps: invoke<number | undefined, void>(),
    // Warren multi-hop settings. Daemon restart required.
    setWarrenMultiHop: invoke<WarrenMultiHopSettings, void>(),
    // Advanced Warren "custom exit" override. The daemon reconnects on
    // change (no restart needed).
    setWarrenCustomExit: invoke<WarrenCustomExitSettings, void>(),
    // Warren NAT-PMP port-forwarding settings. Daemon picks up the
    // new value on the NEXT tunnel reconnect (no restart needed).
    setNatPmpSettings: invoke<NatPmpSettings, void>(),
    setShowBetaReleases: invoke<boolean, void>(),
    setEnableIpv6: invoke<boolean, void>(),
    setLockdownMode: invoke<boolean, void>(),
    setWireguardQuantumResistant: invoke<boolean, void>(),
    setRelaySettings: invoke<RelaySettings, void>(),
    setDnsOptions: invoke<IDnsOptions, void>(),
    addApiAccessMethod: invoke<NewAccessMethodSetting, string | AccessMethodExistsError>(),
    updateApiAccessMethod: invoke<AccessMethodSetting, void | AccessMethodExistsError>(),
    removeApiAccessMethod: invoke<string, void>(),
    setApiAccessMethod: invoke<string, void>(),
    testApiAccessMethodById: invoke<string, boolean>(),
    testCustomApiAccessMethod: invoke<CustomProxy, boolean>(),
    setEnableDaita: invoke<boolean, void>(),
    setDaitaDirectOnly: invoke<boolean, void>(),
    setEnableRecents: invoke<boolean, void>(),
    // End the stand-down this build holds for a higher-priority product
    // environment, restoring the auto-connect and kill switch recorded when
    // it stood down. The daemon refuses it while that environment still
    // asserts the machine.
    clearEnvYield: invoke<void, void>(),
    // Trust the new pubkey served for the
    // `exitIdHex` so future connects to that exit accept it as the
    // baseline. The daemon clears the pending mismatch from
    // WarrenStatus on success.
    trustNewExitKey: invoke<{ exitIdHex: string; newPubkeyHex: string }, TrustNewExitKeyOutcome>(),
    // Clear the entire TOFU pin table. Used by Settings -> "Reset
    // pinned exit keys" when the user wants a fresh baseline (e.g.
    // after switching identity / device).
    resetPinnedExitKeys: invoke<void, number>(),
    // Dismiss the pending pubkey mismatch without trusting the new
    // key. Daemon clears `pubkeyMismatchPending` on WarrenStatus so
    // the modal unmounts; the existing pin is preserved.
    dismissPubkeyMismatch: invoke<void, void>(),
    // Post a forensic report about the mismatch to warren-api
    // (best-effort, no PII). Daemon clears `pubkeyMismatchPending`
    // regardless of the report outcome.
    reportPubkeyMismatch: invoke<WarrenPubkeyMismatch, void>(),
  },
  guiSettings: {
    '': notifyRenderer<IGuiSettingsState>(),
    setEnableSystemNotifications: send<boolean>(),
    // Community-forum banner and tray dot. Separate from the setting above
    // so a user can keep tunnel notifications and drop forum ones, or the
    // reverse.
    setForumNotifications: send<boolean>(),
    // Toast when a forwarded public port opens, moves or closes. Separate
    // from the global toggle so a user can keep this one and drop the rest.
    setPortForwardingNotifications: send<boolean>(),
    setAutoConnect: send<boolean>(),
    setStartMinimized: send<boolean>(),
    setMonochromaticIcon: send<boolean>(),
    setPreferredLocale: invoke<string, ILocaleChange>(),
    setUnpinnedWindow: send<boolean>(),
    setTheme: send<ThemePreference>(),
    // Onboarding wizard gate. Set true when a fresh identity is minted
    // and by the Settings "Replay onboarding" entry, cleared when the
    // wizard is finished or skipped.
    setOnboardingPending: send<boolean>(),
    // Persisted backup gate. Set true when a fresh identity is minted
    // and awaiting recovery-phrase backup, cleared once the backup is
    // confirmed, so a GUI restart mid-backup can re-route to the
    // backup-pending state instead of the main view.
    setBackupPending: send<boolean>(),
    // Put a launch announcement away for good, keyed by its id.
    dismissAnnouncement: send<string>(),
    // Put an informational operator notice away, keyed by its id and wording.
    // A warning or an error has no counterpart: it describes something live
    // that the user cannot act on by hiding it.
    dismissNotice: send<string>(),
    // Put a port-forwarding warning away from the banner, keyed by a digest of
    // its case reference. It stays listed in the port-forwarding view.
    dismissStrike: send<string>(),
  },
  // The account's devices, through the daemon's wallet.
  devices: {
    list: invoke<void, DeviceListResult>(),
    // Revokes the device with this id. Revoking this device is its logout.
    remove: invoke<string, DeviceActionResult>(),
    rename: invoke<IDeviceRename, DeviceActionResult>(),
  },
  account: {
    '': notifyRenderer<IAccountData | undefined>(),
    device: notifyRenderer<DeviceEvent>(),
    create: invoke<void, string>(),
    logout: invoke<LogoutSource, LogoutOutcome>(),
    // Returns the BIP39 mnemonic (12 words) so the user can back it
    // up. Empty string if the identity has never been bootstrapped.
    // The renderer caller must display it with a safety warning and
    // explicit user confirmation.
    getWarrenMnemonic: invoke<void, string>(),
    // Restores an identity from the provided BIP39 mnemonic. BIP39
    // validation is performed daemon-side, and a failure resolves to its
    // cause rather than throwing. The daemon hot-swaps the identity and
    // logs in without requiring a restart.
    setWarrenMnemonic: invoke<string, MnemonicImportResult>(),
    submitVoucher: invoke<string, VoucherResponse>(),
    updateData: invoke<void, void>(),
    // Starts an app-initiated purchase: the main process
    // mints the wpid, opens the checkout in the browser and owns the
    // auto-redeem poll (the renderer is background-throttled while
    // the user pays, so the poll cannot live there).
    buyCredit: invoke<void, void>(),
    // Forces an immediate redeem attempt of every pending purchase
    // (bypasses the focus-check throttle). Wired to the manual
    // "I've completed payment" buttons.
    checkPendingPurchases: invoke<void, void>(),
    // True while the main-process purchase poll is active; drives the
    // "Checking..." labels in the paywall views.
    purchase: notifyRenderer<boolean>(),
    // True while the beta grant of a wallet just created in a beta build has
    // not answered yet (bounded, in memory): a never-activated read is then
    // no out-of-time verdict.
    betaGrantPending: notifyRenderer<boolean>(),
    // Auto-renewal display state: undefined when no mandate
    // is held for the logged-in account.
    renewal: notifyRenderer<RenewalUiState | undefined>(),
    getRenewalState: invoke<void, RenewalUiState | undefined>(),
    disableRenewal: invoke<void, void>(),
    // Opens an archived pre-renewal notice (a PDF) with the system viewer.
    openRenewalNotice: invoke<string, void>(),
    // In-app withdrawal of a purchase this app redeemed in the last 14 days.
    listWithdrawablePurchases: invoke<void, WithdrawablePurchase[]>(),
    declareWithdrawal: invoke<WithdrawalRequest, WithdrawalResult>(),
  },
  accountHistory: {
    '': notifyRenderer<WarrenPubKey | undefined>(),
  },
  autoStart: {
    '': notifyRenderer<boolean>(),
    set: invoke<boolean, void>(),
  },
  problemReport: {
    // Only log viewing remains renderer-facing: the forum attach-logs
    // consent prompt opens the collected report for inspection. Collection
    // happens in the main process (forum-attach deep link) and the old
    // "send report" upload channel is gone, the forum is the support
    // front door.
    viewLog: invoke<string, string>(),
  },
  logging: {
    log: send<ILogEntry>(),
  },
  linuxSplitTunneling: {
    getApplications: invoke<void, ILinuxSplitTunnelingApplication[]>(),
    launchApplication: invoke<ILinuxSplitTunnelingApplication | string, LaunchApplicationResult>(),
    // Launches a program as one of the only ones inside the tunnel, for the
    // include-only mode, through `warren-include`.
    launchIncludedApplication: invoke<
      ILinuxSplitTunnelingApplication | string,
      LaunchApplicationResult
    >(),
    // Launches a program locked to the VPN, blocked whenever no tunnel
    // carries it, through `warren-include --locked`.
    launchLockedApplication: invoke<
      ILinuxSplitTunnelingApplication | string,
      LaunchApplicationResult
    >(),
  },
  macOsSplitTunneling: {
    needFullDiskPermissions: invoke<void, boolean>(),
  },
  splitTunneling: {
    '': notifyRenderer<ISplitTunnelingApplication[]>(),
    setState: invoke<boolean, void>(),
    getApplications: invoke<
      boolean,
      { fromCache: boolean; applications: ISplitTunnelingApplication[] }
    >(),
    addApplication: invoke<ISplitTunnelingApplication | string, void>(),
    removeApplication: invoke<ISplitTunnelingApplication | string, void>(),
    forgetManuallyAddedApplication: invoke<ISplitTunnelingApplication, void>(),
    getSupported: invoke<void, boolean>(),
    isSupported: notifyRenderer<boolean>(),
  },
  // Exclude, include-only and per-app exits (docs/app-routing.md). The
  // excluded apps keep going through `splitTunneling`. An app is either one of
  // the listed applications or a path the user picked, which the main process
  // resolves to the executable the daemon matches.
  appRouting: {
    routes: notifyRenderer<AppRouteStatus[]>(),
    applications: notifyRenderer<ISplitTunnelingApplication[]>(),
    // Every app a per-app exit or the include-only list can name, on every
    // platform (on Linux, the desktop entries keyed by the program they run).
    getApplications: invoke<
      boolean,
      { fromCache: boolean; applications: ISplitTunnelingApplication[] }
    >(),
    // The id the daemon keys a program picked with the file dialog under: the
    // target of a shortcut, the program of a desktop entry.
    resolveApplication: invoke<string, string>(),
    setSplitMode: invoke<AppSplitMode, void>(),
    addIncludedApp: invoke<ISplitTunnelingApplication | string, void>(),
    removeIncludedApp: invoke<string, void>(),
    setAppExitsEnabled: invoke<boolean, void>(),
    setAppExit: invoke<
      { application: ISplitTunnelingApplication | string; exit: ExitChoice },
      void
    >(),
    clearAppExit: invoke<string, void>(),
    // Apps never outside the VPN, blocked whenever it does not carry them.
    addLockedApp: invoke<ISplitTunnelingApplication | string, void>(),
    removeLockedApp: invoke<string, void>(),
  },
};
