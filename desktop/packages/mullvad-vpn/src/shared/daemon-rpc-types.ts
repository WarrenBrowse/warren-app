import { IChangelog } from './ipc-types';

export type DisconnectSource =
  | 'gui-disconnect-button'
  | 'gui-expired-account'
  | 'gui-buy-credit'
  | 'gui-login-unblock'
  | 'gui-device-revoked'
  | 'gui-quit-button'
  | 'tray-disconnect'
  | 'tray-disconnect-quit';

export type LogoutSource = 'gui-logout-button' | 'gui-device-revoked' | 'gui-discard-new-account';

// Only the backup-confirmed log out button erases the on-disk BIP39 identity;
// every other logout preserves it. The daemon reads this as a typed flag of
// the logout request, never from the source label.
export function logoutErasesIdentity(source: LogoutSource): boolean {
  return source === 'gui-logout-button';
}

// How a logout the daemon answered ended. `tunnel-still-up` is its refusal
// when the tunnel did not come down within its bound: nothing was changed, the
// account is still logged in, and a retry can succeed.
export type LogoutOutcome = 'logged-out' | 'tunnel-still-up';

// A logout as the renderer sees it: `failed` is any other failure.
export type LogoutResult = LogoutOutcome | 'failed';

export interface IAccountData {
  expiry: string;
}

// `'no-subscription'` is Warren-specific: warren-api returns 404 on
// `get_account_data` when the current Warren identity has no active
// subscription yet (steady state for a freshly bootstrapped account
// until the user purchases a plan). The daemon maps that 404 to gRPC
// `Code::NotFound`, daemon-rpc.ts maps `NotFound` to this variant,
// and the account-data cache treats it as an expired account so
// `expiredState === 'expired'` in Redux and StateTriggeredNavigation
// routes the user to the "buy plan" screen rather than the main view
// (where a Connect click would otherwise trigger a doomed handshake).
export type AccountDataError = {
  type: 'error';
  error:
    | 'invalid-account'
    | 'too-many-devices'
    | 'list-devices'
    | 'communication'
    | 'no-subscription';
};

export type AccountDataResponse = ({ type: 'success' } & IAccountData) | AccountDataError;

export type AccountNumber = string;

/**
 * Warren wallet identity, encoded as an SS58 address (Substrate
 * address format, network prefix 13295). Such an address is 47-49
 * chars and starts with `wb`, e.g.
 * `wb7kgy8FF4rx4tamkksPfoymeeeZVXLrnSjbBxCun3XhP9DnB`. The underlying
 * key is an Ed25519 public key; the daemon encodes it to SS58 before
 * sending it to the renderer.
 *
 * Replaces the legacy Mullvad `AccountNumber` (10-16 digit) concept.
 * Validation: {@link isWarrenPubKey}. Display: {@link formatWarrenPubKey}.
 */
export type WarrenPubKey = string;
export type Ip = string;
export interface ILocation {
  ipv4?: string;
  ipv6?: string;
  country: string;
  city?: string;
  latitude: number;
  longitude: number;
  mullvadExitIp: boolean;
  hostname?: string;
  entryHostname?: string;
  provider?: string;
}

export enum FirewallPolicyErrorType {
  generic,
  locked,
}

export type FirewallPolicyError =
  | { type: FirewallPolicyErrorType.generic }
  | {
      type: FirewallPolicyErrorType.locked;
      name: string;
      pid: number;
    };

export enum ErrorStateCause {
  authFailed,
  ipv6Unavailable,
  setFirewallPolicyError,
  setDnsError,
  startTunnelError,
  createTunnelDeviceError,
  tunnelParameterError,
  isOffline,
  splitTunnelError,
  needFullDiskPermissions,
  warrenTunnelFlapping,
}

export enum AuthFailedError {
  unknown,
  invalidAccount,
  expiredAccount,
  tooManyConnections,
  // Warren: account explicitly revoked (banned) by the operator.
  banned,
  // Warren: banned specifically for port-forwarding abuse, so the app shows a
  // forwarded-port revocation message. Same fatal handling as banned.
  bannedPortForwarding,
  // Warren: the tokens-only session found no session token the exit admits
  // although the subscription is active; other devices of the account hold
  // them, so the app offers the account's device list.
  noSessionToken,
  // Warren: two distinct exits refused this device's time on the dated
  // session setup, so the app asks for automatic date and time.
  clockSkew,
  // Warren: no session token, and the API that mints them stayed out of
  // reach; the app says so rather than calling the account expired.
  apiUnreachable,
  // Warren: the exit offers no seal at the quantum-resistant floor and no
  // other exit can take the session, so the app says this exit must be updated.
  exitBelowSealFloor,
}

export enum TunnelParameterError {
  noMatchingRelay,
  noMatchingBridgeRelay,
  customTunnelHostResolutionError,
  ipv4Unavailable,
  ipv6Unavailable,
  warrenPubkeyMismatch,
  customExitBelowSealFloor,
}

export type ErrorStateDetails =
  | {
      cause:
        | ErrorStateCause.ipv6Unavailable
        | ErrorStateCause.setDnsError
        | ErrorStateCause.startTunnelError
        | ErrorStateCause.isOffline
        | ErrorStateCause.splitTunnelError
        | ErrorStateCause.needFullDiskPermissions
        | ErrorStateCause.warrenTunnelFlapping;
      blockingError?: FirewallPolicyError;
    }
  | {
      cause: ErrorStateCause.authFailed;
      blockingError?: FirewallPolicyError;
      authFailedError: AuthFailedError;
    }
  | {
      cause: ErrorStateCause.createTunnelDeviceError;
      blockingError?: FirewallPolicyError;
      osError?: number;
    }
  | {
      cause: ErrorStateCause.tunnelParameterError;
      blockingError?: FirewallPolicyError;
      parameterError: TunnelParameterError;
    }
  | {
      cause: ErrorStateCause.setFirewallPolicyError;
      blockingError?: FirewallPolicyError;
      policyError: FirewallPolicyError;
    };

export type AfterDisconnect = 'nothing' | 'block' | 'reconnect';

export type RelayProtocol = 'tcp' | 'udp';

export type Constraint<T> = 'any' | { only: T };
export type LiftedConstraint<T> = 'any' | T;

export function liftConstraint<T>(constraint: Constraint<T>): LiftedConstraint<T> {
  return constraint === 'any' ? constraint : constraint.only;
}
export function wrapConstraint<T>(
  constraint: LiftedConstraint<T> | undefined | null,
): Constraint<T> {
  if (constraint) {
    return constraint === 'any' ? 'any' : { only: constraint };
  }
  return 'any';
}

export type ProxyType = 'shadowsocks' | 'custom';

export enum Ownership {
  any,
  mullvadOwned,
  rented,
}

export type TunnelType = 'wireguard' | 'warren';

export interface ITunnelEndpoint {
  address: string;
  protocol: RelayProtocol;
  quantumResistant: boolean;
  entryEndpoint?: IEndpoint;
  daita: boolean;
  effectiveMtu?: number;
  // How many transport legs the live tunnel bonds, and how many of those do not
  // deliver (the latest in-tunnel probe sweep did not hear them, or they kept
  // sending while receiving nothing back). Both are absent until the daemon has
  // sampled the tunnel once; a defined `legsNotDelivering` of 0 means measured
  // and healthy.
  legsBonded?: number;
  legsNotDelivering?: number;
  tunnelType: TunnelType;
}

export interface IEndpoint {
  address: string;
  transportProtocol: RelayProtocol;
}

export interface IProxyEndpoint {
  address: string;
  protocol: RelayProtocol;
  proxyType: ProxyType;
}

export type DaemonEvent =
  | { tunnelState: TunnelState }
  | { settings: ISettings }
  | { relayList: IRelayListWithEndpointData }
  | { appVersionInfo: IAppVersionInfo }
  | { device: DeviceEvent }
  | { accessMethodSetting: AccessMethodSetting }
  | { newAccountStrike: WarrenAccountStrikeNotice }
  | { appRoutes: AppRouteStatus[] };

export type DaemonAppUpgradeEventStatusDownloadStarted = {
  type: 'APP_UPGRADE_STATUS_DOWNLOAD_STARTED';
};

export type DaemonAppUpgradeEventStatusDownloadProgress = {
  type: 'APP_UPGRADE_STATUS_DOWNLOAD_PROGRESS';
  progress: number;
  server: string;
  timeLeft?: number;
};

export type DaemonAppUpgradeEventStatusAborted = {
  type: 'APP_UPGRADE_STATUS_ABORTED';
};

export type DaemonAppUpgradeEventStatusVerifyingInstaller = {
  type: 'APP_UPGRADE_STATUS_VERIFYING_INSTALLER';
};

export type DaemonAppUpgradeEventStatusVerifiedInstaller = {
  type: 'APP_UPGRADE_STATUS_VERIFIED_INSTALLER';
};

export type DaemonAppUpgradeError = 'DOWNLOAD_FAILED' | 'GENERAL_ERROR' | 'VERIFICATION_FAILED';

export type DaemonAppUpgradeEventError = {
  type: 'APP_UPGRADE_ERROR';
  error: DaemonAppUpgradeError;
};

export type DaemonAppUpgradeEventStatus =
  | DaemonAppUpgradeEventStatusDownloadStarted
  | DaemonAppUpgradeEventStatusDownloadProgress
  | DaemonAppUpgradeEventStatusAborted
  | DaemonAppUpgradeEventStatusVerifyingInstaller
  | DaemonAppUpgradeEventStatusVerifiedInstaller;

export type DaemonAppUpgradeEvent = DaemonAppUpgradeEventStatus | DaemonAppUpgradeEventError;

export interface ITunnelStateRelayInfo {
  endpoint: ITunnelEndpoint;
  location?: ILocation;
}

// The order of the variants match the priority order and can be sorted on.
export enum FeatureIndicator {
  // A requested-but-not-running defense is a warning: it outranks every
  // "feature on" pill so the user cannot miss it.
  daitaUnavailable,
  // Path-health warning: the live tunnel measured an inner-packet budget
  // below the TUN MTU (reduced-MTU underlay); the datapath adapts
  // automatically, this explains WHY throughput may differ.
  reducedMtu,
  // Path-health warning: part of the tunnel's bonded transport legs stopped
  // receiving, so downlink capacity is reduced on an otherwise up tunnel.
  degradedBond,
  daita,
  daitaMultihop,
  quantumResistance,
  multihop,
  splitTunneling,
  lockdownMode,
  lanSharing,
  dnsContentBlockers,
  customDns,
  allowExternalDns,
  serverIpOverride,
}

export type DisconnectedState = {
  state: 'disconnected';
  location?: Partial<ILocation>;
  lockedDown: boolean;
};
export type ConnectingState = {
  state: 'connecting';
  details?: ITunnelStateRelayInfo;
  featureIndicators?: Array<FeatureIndicator>;
};
export type ConnectedState = {
  state: 'connected';
  details: ITunnelStateRelayInfo;
  featureIndicators?: Array<FeatureIndicator>;
};
export type DisconnectingState = {
  state: 'disconnecting';
  details: AfterDisconnect;
  location?: Partial<ILocation>;
};
export type ErrorState = { state: 'error'; details: ErrorStateDetails };

export type TunnelState =
  | DisconnectedState
  | ConnectingState
  | ConnectedState
  | DisconnectingState
  | ErrorState;

export interface RelayLocationCountry extends Partial<RelayLocationCustomList> {
  country: string;
}

export interface RelayLocationCity extends RelayLocationCountry {
  city: string;
}

export interface RelayLocationRelay extends RelayLocationCity {
  hostname: string;
}

export interface RelayLocationCustomList {
  customList: string;
}

export type RelayLocationGeographical =
  | RelayLocationRelay
  | RelayLocationCountry
  | RelayLocationCity;

export type RelayLocation = RelayLocationGeographical | RelayLocationCustomList;

export interface IWireguardConstraints {
  ipVersion: Constraint<IpVersion>;
  useMultihop: boolean;
  entryLocation: Constraint<RelayLocation>;
}

export type IpVersion = 'ipv4' | 'ipv6';

export interface IRelaySettingsNormal {
  location: Constraint<RelayLocation>;
  providers: string[];
  ownership: Ownership;
  wireguardConstraints: IWireguardConstraints;
}

export type ConnectionConfig = {
  wireguard: {
    tunnel: {
      privateKey: string;
      addresses: string[];
    };
    peer: {
      publicKey: string;
      addresses: string[];
      endpoint: string;
    };
    ipv4Gateway: string;
    ipv6Gateway?: string;
  };
};

// types describing the structure of RelaySettings
export interface IRelaySettingsCustom {
  host: string;
  config: ConnectionConfig;
}
export type RelaySettings =
  | {
      normal: IRelaySettingsNormal;
    }
  | {
      customTunnelEndpoint: IRelaySettingsCustom;
    };

export interface IRelayListWithEndpointData {
  relayList: IRelayList;
  wireguardEndpointData: IWireguardEndpointData;
}

export interface IRelayList {
  countries: IRelayListCountry[];
}

export interface IWireguardEndpointData {
  portRanges: [number, number][];
  udp2tcpPorts: number[];
}

export interface IRelayListCountry {
  name: string;
  code: string;
  cities: IRelayListCity[];
}

export interface IRelayListCity {
  name: string;
  code: string;
  latitude: number;
  longitude: number;
  relays: IRelayListHostname[];
}

export interface IRelayListHostname {
  hostname: string;
  provider: string;
  ipv4AddrIn: string;
  includeInCountry: boolean;
  active: boolean;
  weight: number;
  owned: boolean;
  daita: boolean;
  // The absence of this value signals that the relay does not deploy QUIC.
  quic?: Quic;
  lwo: boolean;
}

export type Quic = {
  domain: string;
  token: string;
  addrIn: string[];
};

export interface ITunnelOptions {
  quantumResistant: boolean;
  daita?: IDaitaSettings;
  enableIpv6: boolean;
  dns: IDnsOptions;
}

export interface IDnsOptions {
  state: 'custom' | 'default';
  // Advanced opt-in that lifts the firewall's DNS leak protection: when true, queries to
  // resolvers other than the configured ones (e.g. `dig @1.1.1.1`) are no longer blocked. The
  // queries still travel through the tunnel. Intended for advanced users testing remote DNS.
  allowExternalDns: boolean;
  customOptions: {
    addresses: string[];
  };
  defaultOptions: {
    blockAds: boolean;
    blockTrackers: boolean;
    blockMalware: boolean;
    blockAdultContent: boolean;
    blockGambling: boolean;
    blockSocialMedia: boolean;
  };
}

export type AppVersionInfoSuggestedUpgrade = {
  changelog: IChangelog;
  verifiedInstallerPath?: string;
  version: string;
  // No installer of this release fits this install (a Linux install no
  // supported package manager owns): only the download page can upgrade it.
  manualInstallOnly?: boolean;
};

export interface IAppVersionInfo {
  supported: boolean;
  suggestedUpgrade?: AppVersionInfoSuggestedUpgrade;
  suggestedIsBeta?: boolean;
  // warren-api refused this build because the account now signs in with its
  // post-quantum key set (`update_required`): `supported` is false too, and
  // the forced-update screen names the account as the reason.
  accountUpdateRequired?: boolean;
}

export interface IWarrenIdentity {
  pubkey: WarrenPubKey;
}

export type LoggedInDeviceState = { type: 'logged in'; warrenIdentity: IWarrenIdentity };
export type LoggedOutDeviceState = { type: 'logged out' | 'revoked' };

export type DeviceState = LoggedInDeviceState | LoggedOutDeviceState;

export type DeviceEvent =
  | { type: 'logged in' | 'updated' | 'rotated_key'; deviceState: LoggedInDeviceState }
  | { type: 'logged out' | 'revoked'; deviceState: LoggedOutDeviceState };

export type CustomLists = Array<ICustomList>;

export type Recents = (SinglehopRecentLocation | MultihopRecentLocation)[];

export type SinglehopRecentLocation = {
  type: 'singlehop';
  location: RelayLocation;
};

export type MultihopRecentLocation = {
  type: 'multihop';
  entry: RelayLocation;
  exit: RelayLocation;
};

export interface ICustomList {
  id: string;
  name: string;
  locations: Array<RelayLocationGeographical>;
}

export type NewCustomList = Pick<ICustomList, 'name' | 'locations'>;

export type CustomListError = { type: 'name already exists' };

export type AccessMethodExistsError = { type: 'name already exists' };

// The unicast networks reachable outside the tunnel while local network sharing is on, in CIDR
// notation. `custom` is false while they are the built-in private ranges.
export interface ILanNetworks {
  networks: string[];
  custom: boolean;
}

export interface ISettings {
  allowLan: boolean;
  lanNetworks: ILanNetworks;
  autoConnect: boolean;
  lockdownMode: boolean;
  showBetaReleases: boolean;
  relaySettings: RelaySettings;
  tunnelOptions: ITunnelOptions;
  splitTunnel: SplitTunnelSettings;
  // Exclude, include-only and per-app exits (docs/app-routing.md).
  // `splitTunnel` mirrors the exclusion part for older code paths.
  appRouting: AppRoutingSettings;
  customLists: CustomLists;
  recents?: Recents;
  apiAccessMethods: ApiAccessMethodSettings;
  relayOverrides: Array<RelayOverride>;
  // Persistent warren-api URL. `undefined` if unset (= fallback to
  // upstream Mullvad). Daemon restart required.
  warrenApiUrl?: string;
  // Client-side bandwidth ceiling in bits per second (undefined =
  // unlimited), enforced by the daemon on both tunnel directions.
  warrenMaxRateBps?: number;
  // Warren two-relayed QUIC multi-hop settings.
  // Default = OFF per doctrine `warren_multihop_doctrine_v1`.
  // Daemon restart required to apply.
  warrenMultiHop: WarrenMultiHopSettings;
  // Warren NAT-PMP port-forwarding settings. Default OFF. Pushed
  // live via `setNatPmpSettings` (no daemon restart required: the
  // next tunnel reconnect picks up the new config).
  warrenNatPmp: NatPmpSettings;
  // Advanced "custom exit" override. Default OFF. When enabled with a
  // valid endpoint+pubkey the daemon dials it directly, bypassing the
  // signed registry. Pushed live via `setWarrenCustomExit` (the daemon
  // reconnects on the next change).
  warrenCustomExit: WarrenCustomExitSettings;
  // Note on DAITA v2: Warren reuses Mullvad upstream's
  // existing `wireguard.daita.enabled` toggle rather than introducing
  // a redundant `warrenDaita` field. The daemon-side adapter
  // (talpid-warren-tunnel) reads that boolean and wires it into
  // the multi-hop client's DAITA setup for the Quinn-based Warren tunnel
  // + activates the exit-side `DaitaPool`. The wire path differs
  // (Quinn datagrams + warren-protocol v3 vs WireGuard +
  // maybenot-ffi) but the user surface stays a single switch.
  //
  // Note on multi-exit failover: the daemon performs failover
  // unconditionally (no settings field). The renderer surfaces it via
  // the live `WarrenStatus.failoverCount` banner; there is no toggle.
}

// Transport protocol enum mirrors the gRPC `NatPmpSettings.Proto`
// shape. Default UDP. `both` maps TCP and UDP together on the same
// external port, as an atomic pair (if either leg fails, the rule
// fails as a whole).
export enum NatPmpProto {
  udp = 'udp',
  tcp = 'tcp',
  both = 'both',
}

// One NAT-PMP port-forward rule. Multi-port: a client may hold several
// at once, up to the exit-enforced per-client quota
// (`warren_config::NATPMP_QUOTA_PER_CLIENT_IP`, currently 5). The rule
// identity used by the exit allocator is `(internalPort, protocol)`, so
// every rule must carry a distinct internal port. The UI's "same port
// on your device" model sets `internalPort === suggestedExternalPort`
// (the single port number the user picks opens publicly and is what
// their app binds locally).
export interface NatPmpRule {
  protocol: NatPmpProto;
  // Suggested external (public) port (0 = server picks from its pool).
  suggestedExternalPort: number;
  // Internal port the user's application binds.
  internalPort: number;
}

// Warren NAT-PMP port-forwarding settings. Persisted in
// `Settings.warrenNatPmp` and surfaced via the port-forwarding
// settings view (Warren differentiator since Mullvad / IVPN dropped
// port-forwarding in 2023).
export interface NatPmpSettings {
  enabled: boolean;
  // Requested lifetime in seconds. Exit clamps to [60, 3600] s, so
  // values outside that range are silently capped server-side. UI
  // exposes 1h / 6h / 24h presets that all collapse to 3600 s.
  lifetimeSecs: number;
  // Multi-port source of truth: one entry per port-forward rule. New
  // writes populate this and leave the legacy fields below at 0.
  rules: NatPmpRule[];
  // --- Legacy single-port fields (deprecated) ---
  // Kept for backward compatibility with a pre-multi-port daemon /
  // settings.json; superseded by `rules`. See `effectiveNatPmpRules`.
  protocol: NatPmpProto;
  suggestedExternalPort: number;
  internalPort: number;
}

// The effective list of rules: prefer `rules`, otherwise synthesize one
// from the legacy single-port fields (upgrade path). Returns [] when
// nothing is configured.
export function effectiveNatPmpRules(settings: NatPmpSettings): NatPmpRule[] {
  if (settings.rules.length > 0) {
    return settings.rules;
  }
  if (settings.internalPort !== 0 || settings.suggestedExternalPort !== 0) {
    return [
      {
        protocol: settings.protocol,
        suggestedExternalPort: settings.suggestedExternalPort,
        internalPort: settings.internalPort,
      },
    ];
  }
  return [];
}

// Stable, translatable category for a NAT-PMP mapping failure. Mirrors
// the daemon's `NatPmpStatus.ErrorReason` proto enum so the UI can show
// a localised message instead of the raw `errorMessage` string.
export type NatPmpErrorReason =
  | 'unknown'
  // The exit refused the explicitly requested external port because it
  // is already in use / reserved for another client (strict policy).
  | 'suggested-port-in-use'
  // Pool exhausted, per-client quota, or rate limit.
  | 'out-of-resources'
  // The exit refused the entitlement the rule presented. Usually transient:
  // the daemon asks again after `retryAfterSecs`.
  | 'not-authorized'
  // The rule had no entitlement to present (none could be minted yet, or
  // the issuer served this epoch's batch to another device of the wallet),
  // and the exit refuses a request without one. The daemon asks again after
  // `retryAfterSecs`.
  | 'no-entitlement'
  // The rule had no entitlement to present because the servers refused this
  // device's clock; `clockOffsetSecs` says by how much when they said. Only
  // the system's time settings fix it. The daemon asks again after
  // `retryAfterSecs`.
  | 'clock-skew';

// Lifecycle state of a single NAT-PMP mapping (one per rule).
export type NatPmpMappingState =
  | { state: 'requesting' }
  | {
      state: 'mapped';
      externalPort: number;
      lifetimeGrantedSecs: number;
      // Per-source rate-limit slots still available, as reported by the
      // exit (a SHARED per-client budget - the same value on every
      // mapping). `undefined` when the exit sent no budget trailer. The
      // UI warns at <= 1 and blocks the port controls at 0.
      attemptsRemaining?: number;
      // Seconds until the rate-limit budget grows by one. Drives the
      // "wait before next change" countdown when attemptsRemaining === 0.
      windowResetSecs: number;
    }
  // The exit rate-limited the last port change (too many in a row). The
  // daemon retries automatically after `retryAfterSecs`; the UI blocks
  // the port controls and shows a deban countdown until then.
  | { state: 'rate-limited'; retryAfterSecs: number }
  | {
      state: 'failed';
      errorMessage: string;
      errorReason: NatPmpErrorReason;
      // Set when the daemon asks again on its own: seconds until it does, as
      // of the refusal.
      retryAfterSecs?: number;
      // Set with 'clock-skew' when the servers said: their clock minus this
      // device's, in seconds (negative when this device is ahead).
      clockOffsetSecs?: number;
    }
  // NAT-PMP is off for this mapping (daemon reported DISABLED). Distinct
  // from 'requesting' so the UI does not spin a "requesting…" label
  // forever on a mapping that will never come up.
  | { state: 'disabled' };

// An application that holds a rule's port but cannot answer on it: one
// split tunneling keeps outside the tunnel, or one routed to another exit.
export interface NatPmpHeldOutside {
  // `not-included`: include-only mode, an application not started in the
  // tunnel. `exit-unavailable`: an application given an exit no session can
  // serve now, whose traffic is blocked.
  kind: 'excluded' | 'not-included' | 'routed' | 'exit-unavailable';
  app: string;
}

// One live mapping, tagged with the rule it belongs to (the UI matches
// it to a rule by `internalPort` + `protocol`).
export interface NatPmpMapping {
  internalPort: number;
  protocol: NatPmpProto;
  status: NatPmpMappingState;
  // Absent when no such application holds the port, and also where the
  // system cannot tell who holds it (only Linux tells today).
  heldOutside?: NatPmpHeldOutside;
}

// Live NAT-PMP status. Pushed by the daemon via the `natPmpStatusUpdates`
// IPC channel and read on demand via `getNatPmpSettings`. Multi-port: one
// entry per active rule (empty == nothing mapped).
export interface NatPmpStatus {
  mappings: NatPmpMapping[];
}

// Advanced "custom exit" override persisted in
// Settings.warren_custom_exit. When `enabled` with a valid
// `endpoint`+`pubkeyHex` the daemon dials this single hand-entered exit
// directly, bypassing the signed registry, failover, multi-hop and the
// TOFU pin. `coverDomain` set = v6 X.509 mode (the exit must run a
// matching public certificate); omitted = RPK-via-SNI.
export interface WarrenCustomExitSettings {
  enabled: boolean;
  // Exit UDP endpoint as `host:port` (IPv6 bracketed).
  endpoint: string;
  // Hex-encoded 32-byte Ed25519 server public key (64 hex chars).
  pubkeyHex: string;
  // Optional X.509 cover domain (SNI). Undefined = RPK-via-SNI mode.
  coverDomain?: string;
  // Optional cosmetic UI label.
  label: string;
  // Hex-encoded 32-byte X25519 multi-hop HPKE recipient key (64 hex
  // chars); the sealed payload is encrypted to this key.
  x25519MultihopPubkeyHex: string;
  // Hex-encoded 16-byte exit routing id (32 hex chars) carried in the
  // cleartext multi-hop header (relay id == exit id for a 1-hop circuit).
  exitIdHex: string;
  // The exit string the exit's server prints, as pasted. When set the daemon
  // reads the exit's keys from it alone; the three key fields above are the
  // frozen format of a classical exit, kept for a settings file that has them.
  exitString: string;
}

// Warren multi-hop settings persisted in Settings.warren_multi_hop and
// surfaced via the Warren multi-hop view. `entryCountry` and
// `exitCountry` are ISO 3166 alpha-2 codes; empty string = auto-pick.
export interface WarrenMultiHopSettings {
  enabled: boolean;
  entryCountry: string;
  exitCountry: string;
  // HPKE epoch rotation in milliseconds. Default 4h (14_400_000 ms)
  // per `warren_multihop_doctrine_v1`.
  hpkeEpochRotationMs: number;
}

// TOFU pubkey-pinning mismatch event surfaced to the UI.
// When the daemon-side verify hook detects that the Ed25519 pubkey
// served for a known `exit_id` differs from the locally pinned value,
// it sets this field so the renderer can mount the
// `WarrenPubKeyWarning` modal. `null` (the steady state) means no
// mismatch is pending review.
export interface WarrenPubkeyMismatch {
  // 32-character lower-case hex (16 raw bytes) of the stable
  // `exit_id` for which the pubkey changed.
  exitIdHex: string;
  // 64-character lower-case hex (32 raw bytes) of the previously
  // pinned Ed25519 verifying key.
  pinnedPubkeyHex: string;
  // 64-character lower-case hex (32 raw bytes) of the currently
  // observed key from the signed relay-list.
  observedPubkeyHex: string;
  // Forensic snapshot of the pin's location at first-seen time.
  // Empty string when the pin pre-dates the country/city enrichment.
  countryCode: string;
  city: string;
}

// Live Warren tunnel status snapshot. Pushed by the daemon via the
// `warrenStatusUpdates` IPC channel and read on demand via
// `getWarrenStatus`.
export interface WarrenStatus {
  reconnectCount: number;
  // Time since the last successful reconnect in milliseconds. `null`
  // if no reconnect has been observed yet (fresh session, single-hop).
  lastReconnectAgeMs: number | null;
  obfuscationActive: boolean;
  // Multi-exit failover: number of times the daemon picked an
  // alternative exit after the previous one became unreachable. The
  // renderer surfaces an increment as a toast "Switched to <country>".
  failoverCount: number;
  // Time since the last failover in milliseconds. `null` if no
  // failover has been observed yet.
  lastFailoverAgeMs: number | null;
  // TOFU pubkey-pinning: `null` (steady state) when no
  // mismatch is pending review, populated when the daemon-side
  // verify hook refused a connect because the served Ed25519
  // pubkey differs from the locally pinned value. The renderer
  // mounts `WarrenPubKeyWarning` while this field is non-null and
  // dismisses it after the user picks Trust / Reject / Report.
  pubkeyMismatchPending: WarrenPubkeyMismatch | null;
  // ADR 36: true while the daemon migrated off an exit that entered
  // its maintenance window (drain advisory) and that window has not
  // elapsed yet. The daemon pushes a fresh status when it does, so a
  // banner keyed on this flag self-dismisses.
  maintenanceMigrationActive: boolean;
  // Number of maintenance migrations cancelled because a
  // user-pinned forwarded port could not be reserved on any candidate
  // server, and the matching self-expiring display-window flag. The
  // client stays on the draining server with its ports intact.
  portMigrationCancellations: number;
  portMigrationCancellationActive: boolean;
  // True while the daemon's offline monitor reports the host offline,
  // pushed on the edge itself (before any tunnel-side grace). Drives
  // the immediate "no internet connection" banner in every tunnel
  // state.
  hostOffline: boolean;
  // True while the daemon's in-tunnel egress probe
  // reports the exit not forwarding (drained / half-swapped exit that
  // still answers QUIC keep-alives). Drives the "interrupted" phase
  // with the exit-not-forwarding banner while Connected.
  exitEgressDead: boolean;
  // True when the daemon restored a Secured target state left behind by a
  // run that did not exit cleanly (host crash, power loss, SIGKILL). It is
  // gated by neither auto-connect nor launch on start-up, so it is the one
  // way to be connected with nothing the user configured explaining it.
  // The daemon clears it when the user next sets the target state.
  restoredAfterUncleanShutdown: boolean;
  // Public `GET /v1/network` descriptor fetched by the daemon.
  // Display data only (the compiled product environment stays the
  // authority on WHICH build this is): the beta banner reads the live
  // bandwidth cap from it. `null` until the first successful fetch or
  // when the API predates the endpoint.
  networkInfo: WarrenNetworkInfo | null;
  // Broadcast notices the operator published, verified against the
  // pinned server key by the daemon and already filtered for expiry and
  // this app's version. Displayed above every other banner. Empty in the
  // steady state, and the empty list is also how an erasure clears the
  // banner.
  notices: WarrenNotice[];
  // Verified forum activity counts: one lowercase hex character per
  // anonymous slot, the whole document as the server published it, or
  // `null` while the daemon holds no fresh one (which is how an expiry
  // or a failed verification clears the badge).
  //
  // Deliberately the whole document. The daemon checks the signature and
  // the freshness; only this process knows which slot is the user's, so
  // asking the server about one account never happens.
  forumDigest: string | null;
  // Every OTHER Warren product environment installed alongside this build,
  // as the daemon's cross-environment watcher last saw it. Empty until the
  // first observation, and on a machine running a single product it stays a
  // list of environments that never assert.
  foreignEnvironments: WarrenForeignEnv[];
  // Set while this build has stood down for a higher-priority environment.
  // `null` is the ordinary state. The daemon refuses connect requests while
  // it is set, so every control that would issue one reads it first.
  envYield: WarrenEnvYield | null;
  // Launch announcements the operator published, verified against the pinned
  // server key by the daemon and already filtered for expiry and this app's
  // version. Each one carries everything the card renders, this account's
  // voucher code included. Empty in the steady state, and the empty list is
  // also how a withdrawal clears the card.
  announcements: WarrenAnnouncement[];
  // Port-forward abuse standing of the wallet: the strikes still inside the
  // window and the ban in force. `null` until the daemon learned it, and for
  // a caller that may not see the wallet owner's identity.
  accountStanding: WarrenAccountStanding | null;
  // Set while the token issuer refuses this wallet's refresh for the device
  // clock; `null` once a refresh succeeds. Drives the device clock banner.
  tokenClockSkew: WarrenTokenClockSkew | null;
  // Set once the API refused this device as disconnected without the
  // account's signature over that: the daemon disconnected and kept the
  // identity. Drives the unconfirmed disconnection banner.
  deviceRevocationUnconfirmed: boolean;
  // True while the connection runs outside the location the user chose,
  // because the signed exit roster withdrew every server there for
  // maintenance. Cleared when the connection is back there.
  pinFallbackActive: boolean;
  // Set once the API answered that the account moved to another recovery
  // phrase: the daemon disconnected and logged the wallet out of this device.
  // The login screen says why. Cleared at the next sign-in.
  accountClosed: boolean;
}

// Category of the abuse report behind a strike.
export type WarrenAbuseCategory =
  | 'copyright'
  | 'malware-c2'
  | 'spam'
  | 'scanning'
  | 'phishing'
  | 'csam'
  | 'other';

// A forwarded port closed after an abuse report, recorded against the account.
export interface WarrenAccountStrike {
  // Day of the strike, midnight UTC, in Unix seconds.
  dayUnixSecs: number;
  category: WarrenAbuseCategory;
  // ISO 3166 alpha-2 country of the exit that held the port, when known.
  exitCountry: string | null;
  // The forwarded public port that was closed.
  port: number;
  // Reference to quote when contesting the strike.
  caseReference: string;
}

export interface WarrenAccountBan {
  reason: 'port-forwarding-abuse' | 'other';
  // `null` when the ban is known from an issuer's refusal only.
  bannedAtUnixSecs: number | null;
  // `null` for a ban that does not lapse.
  lapsesAtUnixSecs: number | null;
}

export interface WarrenAccountStanding {
  // Oldest first.
  strikes: WarrenAccountStrike[];
  // Live strikes that ban the account, 0 while unknown.
  threshold: number;
  // Length of the sliding window in days, 0 while unknown.
  windowDays: number;
  ban: WarrenAccountBan | null;
}

// A strike this device had not warned about yet, sent once per strike.
export interface WarrenAccountStrikeNotice {
  strike: WarrenAccountStrike;
  // Rank among the live strikes, oldest first, from 1.
  ordinal: number;
  threshold: number;
}

// One operator-published launch announcement, ready to render as a card: the
// daemon has already applied the expiry and the version range, already
// withheld an unsafe call to action, and already drawn this account's code.
export interface WarrenAnnouncement {
  // Stable for the life of the announcement, so a dismissal persisted
  // against it survives a restart.
  id: string;
  // Plain text, rendered verbatim and escaped. Operator-authored text on
  // every home screen is exactly the phishing surface the daemon-side
  // signature check exists to bound, so it never becomes markup.
  headline: string;
  body: string;
  level: 'info' | 'warning' | 'error';
  // `null` when the announcement carries no call to action AND when its URL
  // failed the safety check: the text still reaches the reader, the link
  // never becomes clickable.
  cta: WarrenAnnouncementCta | null;
  // The voucher code granted to THIS account, `null` when the announcement
  // carries no offer or when this account is outside the cohort (created
  // after publication, which is the offer's stated shape).
  //
  // A bearer token worth a month of service on the other deployment: it
  // belongs on the account's own screen and nowhere else, never in a log, an
  // error or a problem report.
  voucherCode: string | null;
}

// The clickable control under an announcement.
export interface WarrenAnnouncementCta {
  label: string;
  // Always https, checked daemon-side before it reaches here.
  url: string;
}

// One other product environment, as the daemon's watcher last saw it. An
// environment it cannot reach, or whose socket the OS does not vouch for,
// arrives with `asserting: false`: wrongly standing down would disarm this
// build's own kill switch on no evidence.
export interface WarrenForeignEnv {
  // Stable lowercase environment name ('prod', 'staging', 'beta').
  name: string;
  // True when that environment outranks this build, so it is one this build
  // stands down for. False for a lower environment, watched only so the UI
  // can say it will stand down.
  outranksUs: boolean;
  // True when it holds a tunnel in any state other than disconnected, or has
  // its kill switch armed. An installed but idle environment asserts nothing.
  asserting: boolean;
}

// The stand-down this build currently holds.
export interface WarrenEnvYield {
  // Stable lowercase name of the environment that holds the machine.
  yieldedTo: string;
  // True when the daemon would accept the manual re-enable right now, which
  // is the only window the design promises: the higher environment stopped,
  // or disconnected with its kill switch off.
  restorable: boolean;
}

// One operator-published broadcast notice, ready to display: the daemon
// has already applied the expiry and the version range.
export interface WarrenNotice {
  id: string;
  message: string;
  level: 'info' | 'warning' | 'error';
}

// Public environment descriptor served by the API (`GET /v1/network`).
export interface WarrenNetworkInfo {
  environment: string;
  degraded: boolean;
  // Default per-subscriber bandwidth cap in bits per second.
  defaultRateBps?: number;
  paymentsEnabled: boolean;
}

// Outcome of the gRPC `TrustNewExitKey` RPC. The daemon either
// updates the pinned key in the in-memory table (`ok`) or surfaces
// the precise reason the operation failed so the UI can show a
// matching error message.
export type TrustNewExitKeyOutcome =
  | { result: 'ok' }
  | { result: 'exit-not-found' }
  | { result: 'pubkey-mismatch' }
  | { result: 'io-error'; errorMessage: string };

export type SplitTunnelSettings = {
  enableExclusions: boolean;
  appsList: string[];
};

// Which split mode is in force. Exclude and include-only are mutually
// exclusive; both app lists are kept whatever the mode.
export type AppSplitMode = 'off' | 'exclude' | 'include-only';

// Where an app leaves the Internet: a lowercase two-letter country code and,
// optionally, a city code within it. `se` and `se`/`got` are two exits.
export type ExitChoice = {
  country: string;
  city?: string;
};

export type AppExit = {
  app: string;
  exit: ExitChoice;
};

export type AppRoutingSettings = {
  splitMode: AppSplitMode;
  excludedApps: string[];
  includedApps: string[];
  appExitsEnabled: boolean;
  appExits: AppExit[];
  // Apps never outside the VPN, and blocked whenever it does not carry them.
  lockedApps: string[];
};

export type AppRouteState = 'connecting' | 'connected' | 'unavailable';

export type AppRouteUnavailableReason =
  | 'tunnel-down'
  | 'no-token'
  | 'limit-reached'
  | 'no-relay'
  | 'waiting-for-route'
  // This network routes none of the entry servers the route may use.
  | 'no-dialable-network';

// The live state of one exit in force and the apps that use it.
export type AppRouteStatus = {
  exit: ExitChoice;
  state: AppRouteState;
  // Set when `state` is 'unavailable'.
  reason?: AppRouteUnavailableReason;
  publicIp?: string;
  apps: string[];
};

export interface ISocketAddress {
  host: string;
  port: number;
}

export type VoucherResponse =
  | { type: 'success'; newExpiry: string; secondsAdded: number }
  | { type: 'invalid' | 'already_used' | 'expired' | 'not_ready' | 'banned' | 'error' };

// What the daemon answers when asked for the voucher an app-initiated
// purchase paid for: the voucher itself, unredeemed, or why there is none.
export type PurchaseVoucherPull =
  | { type: 'pulled'; voucher: string }
  | { type: 'not_ready' | 'error' };

export interface SocksAuth {
  username: string;
  password: string;
}

export type Socks5LocalCustomProxy = {
  type: 'socks5-local';
  remoteIp: string;
  remotePort: number;
  remoteTransportProtocol: RelayProtocol;
  localPort: number;
};

export type Socks5RemoteCustomProxy = {
  type: 'socks5-remote';
  ip: string;
  port: number;
  authentication?: SocksAuth;
};

export type ShadowsocksCustomProxy = {
  type: 'shadowsocks';
  ip: string;
  port: number;
  password: string;
  cipher: string;
};

export type CustomProxy = Socks5LocalCustomProxy | Socks5RemoteCustomProxy | ShadowsocksCustomProxy;
export type NamedCustomProxy = CustomProxy & { name: string };

export type DirectMethod = { type: 'direct' };

export type AccessMethod = DirectMethod | CustomProxy;

export type NamedAccessMethod<T extends AccessMethod> = T & { name: string };

export type NewAccessMethodSetting<T extends AccessMethod = AccessMethod> = NamedAccessMethod<T> & {
  enabled: boolean;
};

export type AccessMethodSetting<T extends AccessMethod = AccessMethod> =
  NewAccessMethodSetting<T> & {
    id: string;
  };

export type ApiAccessMethodSettings = {
  direct: AccessMethodSetting<DirectMethod>;
  custom: Array<AccessMethodSetting<CustomProxy>>;
};

export interface RelayOverride {
  hostname: string;
  ipv4AddrIn?: string;
  ipv6AddrIn?: string;
}

export interface IDaitaSettings {
  enabled: boolean;
  directOnly: boolean;
}

export function parseSocketAddress(socketAddrStr: string): ISocketAddress {
  const re = new RegExp(/(.+):(\d+)$/);
  const matches = socketAddrStr.match(re);

  if (!matches || matches.length < 3) {
    throw new Error(`Failed to parse socket address from address string '${socketAddrStr}'`);
  }
  const socketAddress: ISocketAddress = {
    host: matches[1],
    port: Number(matches[2]),
  };
  return socketAddress;
}

// Format the exit geolocation ("Country, City") shown as the "Out" address
// when the egress IP is unavailable. In multi-hop the daemon redacts the exit
// egress IP, so the exit is identified by the geolocation the directory does
// disclose. Returns `undefined` when there is no country to show, so the caller
// renders no empty line. A city without a country is not a standalone label.
export function formatExitLocation(country?: string, city?: string): string | undefined {
  if (!country) {
    return undefined;
  }
  return city ? `${country}, ${city}` : country;
}

// A redacted / unspecified socket address (`0.0.0.0:0` or `[::]:0`). The
// Warren daemon publishes the multi-hop exit endpoint as this placeholder when
// the client-facing directory redacts the exit egress IP (censorship
// minimization: the client dials the entry relay and never learns the exit
// IP). It is not a routable endpoint, so the GUI must not render it as an "Out"
// address; the exit is identified by the geoip out IP and country/city instead.
// Only the full host-AND-port-unset form counts: a non-zero port carries
// routing intent and is treated as a real address.
export function isUnspecifiedSocketAddress(socketAddrStr: string): boolean {
  let host: string;
  let port: number;
  try {
    ({ host, port } = parseSocketAddress(socketAddrStr));
  } catch {
    return false;
  }
  const normalizedHost = host.replace(/^\[|\]$/g, '').trim();
  const unspecifiedHost = normalizedHost === '0.0.0.0' || normalizedHost === '::';
  return unspecifiedHost && port === 0;
}

// Extract the host portion of a `host:port` socket-address string,
// dropping the trailing `:port`. IPv6-safe: a bracketed address such as
// `[2a01:...]:7001` keeps everything up to and including the closing `]`
// (the colons inside the brackets are part of the address, not the port
// separator). A bare IPv4 like `204.168.207.130:443` splits on the last
// colon. Used to decide whether two endpoints sit on the same node.
export function socketAddressHost(socketAddrStr: string): string {
  const trimmed = socketAddrStr.trim();
  if (trimmed.startsWith('[')) {
    const closing = trimmed.indexOf(']');
    if (closing !== -1) {
      return trimmed.slice(0, closing + 1);
    }
    return trimmed;
  }
  const lastColon = trimmed.lastIndexOf(':');
  if (lastColon === -1) {
    return trimmed;
  }
  return trimmed.slice(0, lastColon);
}

// A Warren circuit is multi-hop (2 hops) only when the entry/relay node
// and the exit node are DIFFERENT physical nodes, i.e. their host/IP
// differs. A 1-hop circuit reuses the same node as both relay and exit
// with different ports (entry `<ip>:7001`, exit `<ip>:443`), so the port
// MUST be ignored - comparing the full `ip:port` would falsely flag a
// 1-hop circuit as multi-hop. Hosts are compared case-insensitively.
export function isMultihopTunnelEndpoint(endpoint: ITunnelEndpoint): boolean {
  if (!endpoint.entryEndpoint) {
    return false;
  }
  const entryHost = socketAddressHost(endpoint.entryEndpoint.address).toLowerCase();
  const exitHost = socketAddressHost(endpoint.address).toLowerCase();
  return entryHost !== exitHost;
}

export function isMultihopTunnelState(tunnelState: TunnelState): boolean {
  if (
    (tunnelState.state !== 'connected' && tunnelState.state !== 'connecting') ||
    tunnelState.details === undefined
  ) {
    return false;
  }
  return isMultihopTunnelEndpoint(tunnelState.details.endpoint);
}

export function compareRelayLocationCount(lhs: RelayLocation, rhs: RelayLocation): boolean {
  if (
    ('count' in lhs || 'count' in rhs) &&
    !('count' in lhs && 'count' in rhs && lhs.count === rhs.count)
  ) {
    return false;
  }

  return compareRelayLocation(lhs, rhs);
}

export function compareRelayLocation(lhs: RelayLocation, rhs: RelayLocation): boolean {
  if (
    ('customList' in lhs || 'customList' in rhs) &&
    !('customList' in lhs && 'customList' in rhs && lhs.customList === rhs.customList)
  ) {
    return false;
  }

  return compareRelayLocationGeographical(lhs, rhs);
}

export function compareRelayLocationGeographical(lhs: RelayLocation, rhs: RelayLocation): boolean {
  if (
    ('country' in lhs || 'country' in rhs) &&
    !('country' in lhs && 'country' in rhs && lhs.country === rhs.country)
  ) {
    return false;
  }

  if (
    ('city' in lhs || 'city' in rhs) &&
    !('city' in lhs && 'city' in rhs && lhs.city === rhs.city)
  ) {
    return false;
  }

  if (
    ('hostname' in lhs || 'hostname' in rhs) &&
    !('hostname' in lhs && 'hostname' in rhs && lhs.hostname === rhs.hostname)
  ) {
    return false;
  }

  return true;
}

export function compareRelayLocationLoose(lhs?: RelayLocation, rhs?: RelayLocation) {
  if (lhs && rhs) {
    return compareRelayLocation(lhs, rhs);
  } else {
    return lhs === rhs;
  }
}

/** A token refresh refused for this device's clock. `offsetSecs` is the
 * servers' clock minus this device's, when the refusal said: negative for a
 * device running ahead. */
export interface WarrenTokenClockSkew {
  offsetSecs?: number;
}
