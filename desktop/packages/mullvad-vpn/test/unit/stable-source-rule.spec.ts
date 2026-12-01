import { describe, expect, it } from 'vitest';

import {
  newRule,
  ruleOffersStableSource,
  withProtocol,
} from '../../src/renderer/features/port-forwarding/mapping';
import { NatPmpProto, NatPmpRule } from '../../src/shared/daemon-rpc-types';

function rule(internalPort: number, protocol: NatPmpProto, stableSource?: boolean): NatPmpRule {
  return { protocol, suggestedExternalPort: internalPort, internalPort, stableSource };
}

describe('the stable source port of a rule', () => {
  it('is offered for a rule that carries UDP only', () => {
    expect(ruleOffersStableSource(NatPmpProto.udp)).toBe(true);
    expect(ruleOffersStableSource(NatPmpProto.both)).toBe(true);
    expect(ruleOffersStableSource(NatPmpProto.tcp)).toBe(false);
  });

  // A setting that makes a socket linkable across destinations is opt-in.
  it('is off on a new rule, which still offers it', () => {
    const created = newRule(50000);
    expect(created.stableSource).toBe(false);
    expect(ruleOffersStableSource(created.protocol)).toBe(true);
  });

  it('is dropped when the rule moves to TCP and kept otherwise', () => {
    expect(withProtocol(rule(50000, NatPmpProto.udp, true), NatPmpProto.tcp).stableSource).toBe(
      false,
    );
    expect(withProtocol(rule(50000, NatPmpProto.udp, true), NatPmpProto.both).stableSource).toBe(
      true,
    );
    expect(withProtocol(rule(50000, NatPmpProto.both, false), NatPmpProto.udp).stableSource).toBe(
      false,
    );
  });
});
