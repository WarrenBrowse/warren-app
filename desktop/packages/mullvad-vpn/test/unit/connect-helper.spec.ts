import { describe, expect, it } from 'vitest';

import { accountOutOfTime, NEVER_ACTIVATED_EXPIRY } from '../../src/shared/account-expiry';
import {
  connectEnabled,
  disconnectEnabled,
  reconnectEnabled,
} from '../../src/shared/connect-helper';

// The tray menu offered Connect to an account whose time had run out
// (2026-12-20). The daemon then dials, the exit refuses the account, and the
// kill switch walls the host until the user disconnects: the click cut the
// internet instead of connecting. The window shows the out-of-time view in that
// state, and the tray now agrees with it.
describe('the connect actions of an account', () => {
  it('offer Connect to a disconnected account that has time', () => {
    expect(connectEnabled(true, true, 'disconnected', false)).toBe(true);
  });

  it('withhold Connect once the account is out of time', () => {
    expect(connectEnabled(true, true, 'disconnected', true)).toBe(false);
  });

  it('withhold Reconnect once the account is out of time', () => {
    expect(reconnectEnabled(true, true, 'error', true)).toBe(false);
  });

  it('offer Reconnect to a connected account that has time', () => {
    expect(reconnectEnabled(true, true, 'connected', false)).toBe(true);
  });

  it('keep Disconnect for an out-of-time account the kill switch blocks', () => {
    expect(disconnectEnabled(true, 'error')).toBe(true);
  });
});

describe('accountOutOfTime', () => {
  it('reads an account past its expiry as out of time', () => {
    expect(accountOutOfTime({ expiry: '2020-01-01T00:00:00.000Z' })).toBe(true);
  });

  it('reads a wallet that never had time as out of time', () => {
    expect(accountOutOfTime({ expiry: NEVER_ACTIVATED_EXPIRY })).toBe(true);
  });

  it('reads an account with time left as in time', () => {
    expect(accountOutOfTime({ expiry: new Date(Date.now() + 86_400_000).toISOString() })).toBe(
      false,
    );
  });

  // A start without the API (offline, or the API down) has no account data
  // yet; the daemon decides then, so the user can still connect.
  it('reads an account whose data has not arrived as in time', () => {
    expect(accountOutOfTime(undefined)).toBe(false);
  });
});
