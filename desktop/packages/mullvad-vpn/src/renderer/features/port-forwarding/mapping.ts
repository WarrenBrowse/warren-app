import { NatPmpMapping, NatPmpProto, NatPmpRule } from '../../../shared/daemon-rpc-types';

/** The user-facing port of a rule (internal == suggested external in the
 * "same port on your device" model; fall back to either if one is 0). Used for
 * display, de-duplication and list keys - NOT for matching a live mapping (see
 * {@link mappingForRule}). */
export function rulePort(rule: NatPmpRule): number {
  return rule.internalPort !== 0 ? rule.internalPort : rule.suggestedExternalPort;
}

/** Find the live mapping matching a rule by its exit-side identity
 * `(internalPort, protocol)` - the exact key the daemon stores mappings under.
 *
 * Match on the raw `internalPort`, NOT `rulePort()`: an auto rule has
 * `internalPort === 0` (with the granted public port carried in
 * `externalPort`), so the daemon reports the mapping with `internalPort: 0`.
 * Matching on `rulePort()` (which falls back to `suggestedExternalPort`) would
 * look for `internalPort === <suggested>` and never find the live mapping,
 * stranding the row on "pending…" forever even though the exit mapped the port
 * successfully. */
export function mappingForRule(
  mappings: NatPmpMapping[],
  rule: NatPmpRule,
): NatPmpMapping | undefined {
  return mappings.find((m) => m.protocol === rule.protocol && m.internalPort === rule.internalPort);
}

/** The port to SHOW in a rule's input - the single source of truth that cannot
 * diverge from the live status displayed on its right.
 *
 * For an AUTO rule (`suggestedExternalPort === 0`: the user let the exit pick
 * the public port) that the exit has GRANTED, the applied port is that granted
 * external port, NOT the device port the rule started from. Without this, after
 * "assign a free port" the input keeps showing the old port P while the status
 * shows the granted port Q - a confusing divergence. For a manual rule (or one
 * that is not yet mapped) it is the rule's own committed port. */
export function appliedPort(rule: NatPmpRule, mapping: NatPmpMapping | undefined): number {
  if (rule.suggestedExternalPort === 0 && mapping?.status.state === 'mapped') {
    return mapping.status.externalPort;
  }
  return rulePort(rule);
}

/** Human label for a rule protocol. */
export function protocolLabel(protocol: NatPmpProto): string {
  switch (protocol) {
    case NatPmpProto.tcp:
      return 'TCP';
    case NatPmpProto.both:
      return 'TCP+UDP';
    default:
      return 'UDP';
  }
}

/** Whether two rule protocols cover an overlapping transport: `both`
 * shares its external port's TCP and UDP slots, so it collides with any
 * other protocol choice on the same port. */
export function protocolsOverlap(a: NatPmpProto, b: NatPmpProto): boolean {
  return a === b || a === NatPmpProto.both || b === NatPmpProto.both;
}

// The daemon's per-wallet budget (`NATPMP_QUOTA_PER_CLIENT_IP`) and the share
// of it the direct peer-to-peer applications may hold
// (`talpid_warren_tunnel::direct_p2p::MAX_APP_LEASES`).
const ENTITLEMENTS = 5;
export const APP_LEASE_MAX = 2;

/** The live mappings the direct peer-to-peer applications hold. */
export function directP2pMappings(mappings: NatPmpMapping[]): NatPmpMapping[] {
  return mappings.filter((m) => m.origin === 'application');
}

/** How many entitlements the applications may hold next to `ruleCount` rules. */
export function appLeaseCap(ruleCount: number): number {
  return Math.max(0, Math.min(APP_LEASE_MAX, ENTITLEMENTS - ruleCount));
}

/** Whether the rules and the applications' mappings hold every entitlement. */
export function entitlementsExhausted(ruleCount: number, appMappingCount: number): boolean {
  return ruleCount + appMappingCount >= ENTITLEMENTS;
}

/** The file name of an executable path, `/` or `\` separated. */
export function executableName(path: string): string {
  const parts = path.split(/[\\/]/);
  return parts[parts.length - 1] || path;
}

// Interpreters and runtimes: the daemon recognizes the file that runs, so
// listing one of these lists every script or program it runs.
const RUNS_OTHER_PROGRAMS =
  /^(python|pypy|java|node|nodejs|deno|bun|ruby|perl|php|lua|luajit|tclsh|wish|sh|bash|dash|zsh|ksh|fish|mono|dotnet|wine|wine64|electron|rscript|osascript)[\d.]*$/;

/** Whether the executable at `path` is an interpreter or a runtime. */
export function runsOtherPrograms(path: string): boolean {
  const name = executableName(path)
    .toLowerCase()
    .replace(/\.exe$/, '');
  return RUNS_OTHER_PROGRAMS.test(name);
}

/** Whether a rule of this protocol can ask for a stable source port: the exit
 * keeps the source port of UDP mappings only. */
export function ruleOffersStableSource(protocol: NatPmpProto): boolean {
  return protocol !== NatPmpProto.tcp;
}

/** A rule the user just added on `port`: TCP and UDP, the same port on the
 * device, and no stable source port until the user asks for one, since it
 * makes whatever binds the port linkable across the destinations it talks
 * to. */
export function newRule(port: number): NatPmpRule {
  return {
    protocol: NatPmpProto.both,
    suggestedExternalPort: port,
    internalPort: port,
    stableSource: false,
  };
}

/** The rule moved to another protocol. A TCP rule drops its stable source
 * port, so moving it back to UDP never turns it on behind the user's back. */
export function withProtocol(rule: NatPmpRule, protocol: NatPmpProto): NatPmpRule {
  const port = rulePort(rule);
  return {
    ...rule,
    protocol,
    suggestedExternalPort: port,
    internalPort: port,
    stableSource: ruleOffersStableSource(protocol) ? rule.stableSource : false,
  };
}

/** What the copy button puts in the clipboard for a rule: the decimal public
 * port, alone, so it can be pasted straight into a torrent client's incoming
 * port field. `undefined` while the rule holds no grant, which is what hides
 * the button: a port carried on any other state is stale, and pasting it would
 * point an application at a port the exit no longer forwards. */
export function clipboardTextForMapping(mapping: NatPmpMapping | undefined): string | undefined {
  return mapping?.status.state === 'mapped' ? String(mapping.status.externalPort) : undefined;
}

/** How far off this device's clock is, for a rule the servers refused for
 * it: `seconds` is undefined when the refusal did not say by how much. */
export type ClockSkew = { seconds: number; direction: 'ahead' | 'behind' } | { seconds: undefined };

/** The clock refusal a rule is failing on, or `undefined` for any other
 * state. The offset is the servers' clock minus this device's, so a negative
 * one is a device running ahead. */
export function clockSkewOf(mapping: NatPmpMapping | undefined): ClockSkew | undefined {
  if (mapping?.status.state !== 'failed' || mapping.status.errorReason !== 'clock-skew') {
    return undefined;
  }
  const offset = mapping.status.clockOffsetSecs;
  if (offset === undefined) {
    return { seconds: undefined };
  }
  return { seconds: Math.abs(offset), direction: offset < 0 ? 'ahead' : 'behind' };
}

/** Why the main-screen chip is red, the most actionable reason first: a
 * port conflict (fixed in the port-forwarding screen), then the device's
 * clock (fixed in the system's time settings), then anything else.
 * `undefined` when no rule failed. */
export function blockedChipReason(
  mappings: NatPmpMapping[],
): 'port-in-use' | 'clock-skew' | 'blocked' | undefined {
  const failed = mappings.flatMap((m) => (m.status.state === 'failed' ? [m.status] : []));
  if (failed.length === 0) {
    return undefined;
  }
  if (failed.some((status) => status.errorReason === 'suggested-port-in-use')) {
    return 'port-in-use';
  }
  if (failed.some((status) => status.errorReason === 'clock-skew')) {
    return 'clock-skew';
  }
  return 'blocked';
}
