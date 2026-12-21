import { describe, expect, it } from 'vitest';

import { TunnelState } from '../../src/shared/daemon-rpc-types';
import {
  AccountExpiredNotificationProvider,
  isNeverActivatedExpiry,
  NEVER_ACTIVATED_EXPIRY,
} from '../../src/shared/notifications/account-expired';

const disconnected: TunnelState = { state: 'disconnected', lockedDown: false };
const lapsed = '2020-01-01T00:00:00.000Z';

// A wallet just created has no subscription row until its first time is
// credited, and the account-data cache renders that as the epoch expiry. The
// "Account is out of time" toast fired on that state: on a Windows beta first
// run (topic 195) it read as "the account is broken", and on a production
// account created in the wizard it fired before the plan step had even been
// shown (2026-12-20). The account has not run out of anything yet; the wizard
// and the out-of-time view are where it gets its first time.
describe('AccountExpiredNotificationProvider on a wallet that never had time', () => {
  it('names the never-activated sentinel the cache produces', () => {
    expect(isNeverActivatedExpiry(NEVER_ACTIVATED_EXPIRY)).toBe(true);
    expect(isNeverActivatedExpiry(lapsed)).toBe(false);
  });

  it('stays silent while the wallet has never had time', () => {
    const provider = new AccountExpiredNotificationProvider({
      accountExpiry: NEVER_ACTIVATED_EXPIRY,
      tunnelState: disconnected,
    });
    expect(provider.mayDisplay()).toBe(false);
  });

  it('fires once the time of an account has run out', () => {
    const provider = new AccountExpiredNotificationProvider({
      accountExpiry: lapsed,
      tunnelState: disconnected,
    });
    expect(provider.mayDisplay()).toBe(true);
  });
});
