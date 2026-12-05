import * as grpcTypes from 'management-interface/management-interface/grpc-types';
import { describe, expect, it } from 'vitest';

import { convertFromNatPmpStatus } from '../../src/main/grpc-type-convertions';
import {
  heldOutsideNotice,
  whileShown,
} from '../../src/renderer/features/port-forwarding/held-outside';
import { NatPmpMapping, NatPmpProto } from '../../src/shared/daemon-rpc-types';
import { importForProductEnv } from './client-rules';

type HeldOutsideModule = typeof import('../../src/renderer/features/port-forwarding/held-outside');
type LinuxLauncherModule = typeof import('../../src/main/linux-split-tunneling');

function decoded(mapping: grpcTypes.NatPmpStatus.Mapping): NatPmpMapping {
  const status = new grpcTypes.NatPmpStatus();
  status.setMappingsList([mapping]);
  const wire = grpcTypes.NatPmpStatus.deserializeBinary(status.serializeBinary());
  return convertFromNatPmpStatus(wire).mappings[0];
}

function mapped(): grpcTypes.NatPmpStatus.Mapping {
  const mapping = new grpcTypes.NatPmpStatus.Mapping();
  mapping.setInternalPort(6881);
  mapping.setState(grpcTypes.NatPmpStatus.State.MAPPED);
  mapping.setExternalPort(58291);
  return mapping;
}

describe('a forwarded port held by an application outside the tunnel', () => {
  it('reads the excluded application the daemon names', () => {
    const mapping = mapped();
    mapping.setHeldByExcludedApp('qbittorrent');

    expect(decoded(mapping).heldOutside).to.deep.equal({ kind: 'excluded', app: 'qbittorrent' });
  });

  it('reads the routed application the daemon names', () => {
    const mapping = mapped();
    mapping.setHeldByRoutedApp('transmission');

    expect(decoded(mapping).heldOutside).to.deep.equal({ kind: 'routed', app: 'transmission' });
  });

  it('has nothing to say when the daemon named nobody', () => {
    expect(decoded(mapped()).heldOutside).to.be.undefined;
  });

  it('says the excluded application cannot answer port forwarding traffic', () => {
    const notice = heldOutsideNotice({
      internalPort: 6881,
      protocol: NatPmpProto.tcp,
      status: { state: 'requesting' },
      heldOutside: { kind: 'excluded', app: 'qbittorrent' },
    });

    expect(notice).to.equal(
      'qbittorrent holds this port, and split tunneling keeps it outside the tunnel, so it cannot answer port forwarding traffic. Put it back in the tunnel to use this rule.',
    );
  });

  it('says the routed application cannot answer port forwarding traffic', () => {
    const notice = heldOutsideNotice({
      internalPort: 6881,
      protocol: NatPmpProto.tcp,
      status: { state: 'requesting' },
      heldOutside: { kind: 'routed', app: 'transmission' },
    });

    expect(notice).to.equal(
      'transmission holds this port and goes through another exit, so it cannot answer port forwarding traffic. Remove its exit to use this rule.',
    );
  });

  it('reads the application left outside for not being started in the tunnel', () => {
    const mapping = mapped();
    mapping.setHeldByAppNotIncluded('qbittorrent');

    expect(decoded(mapping).heldOutside).to.deep.equal({
      kind: 'not-included',
      app: 'qbittorrent',
    });
  });

  it('tells an application left outside how to start it in the tunnel, naming the mode as the UI does', () => {
    const notice = heldOutsideNotice({
      internalPort: 6881,
      protocol: NatPmpProto.tcp,
      status: { state: 'requesting' },
      heldOutside: { kind: 'not-included', app: 'qbittorrent' },
    });

    expect(notice).to.equal(
      'qbittorrent holds this port but was not started in the tunnel, so with "VPN only for chosen apps" it stays outside and cannot answer port forwarding traffic. Start it with warren-include to use this rule.',
    );
  });

  // A beta package installs `warren-include-beta` and no `warren-include`: the
  // notice of 1.1.65 sent beta users to a command that was not there.
  for (const [env, command] of [
    ['prod', 'warren-include'],
    ['beta', 'warren-include-beta'],
    ['staging', 'warren-include-staging'],
  ] as const) {
    it(`names the launcher the ${env} package installs`, async () => {
      const held = await importForProductEnv<HeldOutsideModule>(
        env,
        '../../src/renderer/features/port-forwarding/held-outside',
      );
      const launcher = await importForProductEnv<LinuxLauncherModule>(
        env,
        '../../src/main/linux-split-tunneling',
      );

      const notice = held.heldOutsideNotice({
        internalPort: 6881,
        protocol: NatPmpProto.tcp,
        status: { state: 'requesting' },
        heldOutside: { kind: 'not-included', app: 'qbittorrent' },
      });

      expect(notice).to.contain(`Start it with ${command} to use this rule.`);
      expect(launcher.linuxLauncherPath('warren-include')).to.equal(`/usr/bin/${command}`);
    });
  }

  it('reads an application blocked for an unavailable exit apart from a routed one', () => {
    const mapping = mapped();
    mapping.setHeldByAppWithUnavailableExit('i8routed');

    expect(decoded(mapping).heldOutside).to.deep.equal({
      kind: 'exit-unavailable',
      app: 'i8routed',
    });
  });

  it('says an application blocked for an unavailable exit cannot answer, and how to fix it', () => {
    const notice = heldOutsideNotice({
      internalPort: 47109,
      protocol: NatPmpProto.tcp,
      status: { state: 'requesting' },
      heldOutside: { kind: 'exit-unavailable', app: 'i8routed' },
    });

    expect(notice).to.equal(
      'i8routed holds this port but is blocked, as the exit it was given is unavailable, so it cannot answer port forwarding traffic. Remove its exit or choose one that is available to use this rule.',
    );
  });

  it('shows no line for a rule nobody outside the tunnel holds', () => {
    expect(heldOutsideNotice(undefined)).to.be.undefined;
    expect(
      heldOutsideNotice({
        internalPort: 6881,
        protocol: NatPmpProto.tcp,
        status: { state: 'requesting' },
      }),
    ).to.be.undefined;
  });

  it('asks for no judgement while the window is hidden', () => {
    let asked = 0;
    const doc = { hidden: true };
    const tick = whileShown(() => asked++, doc);

    tick();
    expect(asked).to.equal(0);

    doc.hidden = false;
    tick();
    expect(asked).to.equal(1);
  });
});
