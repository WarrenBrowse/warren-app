import * as grpcTypes from 'management-interface/management-interface/grpc-types';
import { describe, expect, it } from 'vitest';

import { getDefaultSettings } from '../../src/main/default-settings';
import {
  convertFromTunnelState,
  convertToWarrenCustomExitSettings,
} from '../../src/main/grpc-type-convertions';
import {
  exitStringIsValid,
  withoutSeparateKeys,
} from '../../src/renderer/features/warren-custom-exit/utils';
import {
  ErrorStateCause,
  TunnelParameterError,
  TunnelState,
} from '../../src/shared/daemon-rpc-types';
import { ErrorNotificationProvider } from '../../src/shared/notifications';

// A short stand-in with the shape of a paste: the daemon reads the real
// string through the engine's reader.
const PASTE = 'wgexit1:3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c0100010020d04ab232';

describe('the exit string field', () => {
  it('takes a paste, wrapped over lines or not', () => {
    expect(exitStringIsValid(PASTE)).toBe(true);
    expect(exitStringIsValid(`${PASTE.slice(0, 20)}\n  ${PASTE.slice(20)}\n`)).toBe(true);
    expect(exitStringIsValid('')).toBe(true);
  });

  it('refuses a key pasted alone, without the version prefix', () => {
    expect(exitStringIsValid('d04ab232'.repeat(8))).toBe(false);
    expect(exitStringIsValid('wgexit1:not hex')).toBe(false);
  });
});

describe('a pasted exit string', () => {
  it('replaces the separate keys of the frozen format and keeps the rest', () => {
    const stored = {
      ...getDefaultSettings().warrenCustomExit,
      enabled: true,
      endpoint: '203.0.113.5:443',
      label: 'Home',
      pubkeyHex: 'aa'.repeat(32),
      x25519MultihopPubkeyHex: 'bb'.repeat(32),
      exitIdHex: 'cc'.repeat(16),
      exitString: PASTE,
    };

    expect(withoutSeparateKeys(stored)).toEqual({
      ...stored,
      pubkeyHex: '',
      x25519MultihopPubkeyHex: '',
      exitIdHex: '',
    });
  });

  it('reaches the daemon as pasted', () => {
    const sent = convertToWarrenCustomExitSettings({
      ...getDefaultSettings().warrenCustomExit,
      enabled: true,
      endpoint: '203.0.113.5:443',
      exitString: PASTE,
    });

    expect(sent.getExitString()).toBe(PASTE);
  });
});

// The daemon refuses a custom exit that offers no seal at the quantum-resistant
// floor before any dial, with its own cause: the banner tells the owner what
// to do with the server rather than that no server matched.
describe('a custom exit below the seal floor', () => {
  it('crosses the management interface as its own cause', () => {
    const errorState = new grpcTypes.ErrorState();
    errorState.setCause(grpcTypes.ErrorState.Cause.TUNNEL_PARAMETER_ERROR);
    errorState.setParameterError(grpcTypes.ErrorState.GenerationError.CUSTOM_EXIT_BELOW_SEAL_FLOOR);
    const blocked = new grpcTypes.TunnelState.Error();
    blocked.setErrorState(errorState);
    const sent = new grpcTypes.TunnelState();
    sent.setError(blocked);

    expect(convertFromTunnelState(sent)).toEqual({
      state: 'error',
      details: {
        blockingError: undefined,
        cause: ErrorStateCause.tunnelParameterError,
        parameterError: TunnelParameterError.customExitBelowSealFloor,
      },
    });
  });

  it('names the remedy', () => {
    const tunnelState = {
      state: 'error',
      details: {
        cause: ErrorStateCause.tunnelParameterError,
        parameterError: TunnelParameterError.customExitBelowSealFloor,
      },
    } as TunnelState;
    const notification = new ErrorNotificationProvider({
      tunnelState,
      hasExcludedApps: false,
      splitTunnelingSupported: true,
      ban: null,
      locale: 'en',
    }).getInAppNotification()!;

    expect(notification.subtitle).toBe(
      'Your custom exit does not offer quantum-resistant encryption. Update its server, then paste the exit string it prints.',
    );
  });
});
