import { describe, expect, it } from 'vitest';

import {
  APP_LEASE_MAX,
  appLeaseCap,
  directP2pMappings,
  entitlementsExhausted,
  executableName,
  runsOtherPrograms,
} from '../../src/renderer/features/port-forwarding/mapping';
import { NatPmpMapping, NatPmpProto, ruleMappings } from '../../src/shared/daemon-rpc-types';

function mapped(
  internalPort: number,
  origin?: 'rule' | 'application',
  externalPort = internalPort,
): NatPmpMapping {
  return {
    internalPort,
    protocol: NatPmpProto.udp,
    status: { state: 'mapped', externalPort, lifetimeGrantedSecs: 300, windowResetSecs: 60 },
    origin,
  };
}

describe('the origin of a mapping', () => {
  it('splits the rules from the direct peer-to-peer applications', () => {
    const mappings = [mapped(50000, 'rule'), mapped(50001), mapped(47033, 'application')];
    expect(ruleMappings(mappings).map((m) => m.internalPort)).toEqual([50000, 50001]);
    expect(directP2pMappings(mappings).map((m) => m.internalPort)).toEqual([47033]);
  });
});

describe('the entitlements left for applications', () => {
  it('are at most two and never more than the rules leave free', () => {
    expect(appLeaseCap(0)).toBe(APP_LEASE_MAX);
    expect(appLeaseCap(3)).toBe(2);
    expect(appLeaseCap(4)).toBe(1);
    expect(appLeaseCap(5)).toBe(0);
  });

  it('are exhausted once rules and application mappings hold all five', () => {
    expect(entitlementsExhausted(5, 0)).toBe(true);
    expect(entitlementsExhausted(3, 2)).toBe(true);
    expect(entitlementsExhausted(3, 1)).toBe(false);
    expect(entitlementsExhausted(0, 2)).toBe(false);
  });
});

describe('executableName', () => {
  it('names an application by the last part of its path on every platform', () => {
    expect(executableName('/usr/bin/sendme')).toBe('sendme');
    expect(executableName('C:\\Program Files\\iroh\\dumbpipe.exe')).toBe('dumbpipe.exe');
  });
});

describe('runsOtherPrograms', () => {
  it('flags an interpreter or a runtime, whose identity covers every script it runs', () => {
    for (const path of [
      '/usr/bin/python3',
      '/usr/bin/python3.12',
      '/usr/lib/jvm/java-17-openjdk/bin/java',
      '/usr/bin/node',
      '/bin/bash',
      '/usr/bin/perl5.36',
      'C:\\Python312\\python.exe',
    ]) {
      expect(runsOtherPrograms(path), path).toBe(true);
    }
  });

  it('leaves a program that runs only itself alone', () => {
    for (const path of [
      '/usr/bin/sendme',
      '/opt/iroh/dumbpipe',
      '/usr/bin/pythonic',
      '/usr/bin/shotwell',
    ]) {
      expect(runsOtherPrograms(path), path).toBe(false);
    }
  });
});
