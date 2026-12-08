import { describe, expect, it } from 'vitest';

import { AuthFailedError, ErrorStateCause, TunnelState } from '../../src/shared/daemon-rpc-types';
import { ErrorNotificationProvider } from '../../src/shared/notifications';

function blockedForAnExitBelowTheFloor(): ErrorNotificationProvider {
  const tunnelState = {
    state: 'error',
    details: {
      cause: ErrorStateCause.authFailed,
      authFailedError: AuthFailedError.exitBelowSealFloor,
    },
  } as TunnelState;
  return new ErrorNotificationProvider({
    tunnelState,
    hasExcludedApps: false,
    splitTunnelingSupported: true,
    ban: null,
    locale: 'en',
  });
}

// The daemon blocks with `exitBelowSealFloor` when the exit the user chose
// offers no post-quantum seal and no other exit can take its place: a redial
// meets the same refusal, so the banner says the exit must be updated rather
// than asking for a report.
describe('a block held for an exit below the seal floor', () => {
  it('says this exit must be updated', () => {
    const notification = blockedForAnExitBelowTheFloor().getInAppNotification()!;

    expect(notification.title).to.equal('BLOCKING INTERNET');
    expect(notification.subtitle).to.equal(
      'This server must be updated before you can connect to it: it does not offer quantum-resistant encryption.',
    );
  });
});
