import { describe, expect, it } from 'vitest';

import {
  convertFromNatPmpSettings,
  convertToNatPmpSettings,
} from '../../src/main/grpc-type-convertions';
import { NatPmpProto, NatPmpSettings } from '../../src/shared/daemon-rpc-types';

describe('NAT-PMP settings conversion', () => {
  // The desktop rewrites the whole settings object on every change: a field
  // it does not carry would be erased the first time the user edits a port.
  it('keeps a rule stable source port', () => {
    const settings: NatPmpSettings = {
      enabled: true,
      lifetimeSecs: 3600,
      rules: [
        {
          protocol: NatPmpProto.udp,
          suggestedExternalPort: 0,
          internalPort: 47001,
          stableSource: true,
        },
        { protocol: NatPmpProto.tcp, suggestedExternalPort: 0, internalPort: 8080 },
      ],
      protocol: NatPmpProto.udp,
      suggestedExternalPort: 0,
      internalPort: 0,
    };

    const back = convertFromNatPmpSettings(convertToNatPmpSettings(settings));

    expect(back.rules[0].stableSource).toBe(true);
    expect(back.rules[1].stableSource).toBe(false);
  });
});
