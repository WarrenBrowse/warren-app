import { describe, expect, it } from 'vitest';

import { AuthFailedError, ErrorStateCause, TunnelState } from '../../src/shared/daemon-rpc-types';
import { ErrorNotificationProvider } from '../../src/shared/notifications';

function blockedForAnUnreachableApi(): ErrorNotificationProvider {
  const tunnelState = {
    state: 'error',
    details: { cause: ErrorStateCause.authFailed, authFailedError: AuthFailedError.apiUnreachable },
  } as TunnelState;
  return new ErrorNotificationProvider({
    tunnelState,
    hasExcludedApps: false,
    splitTunnelingSupported: true,
    ban: null,
    locale: 'en',
  });
}

// The daemon blocks with `apiUnreachable` when it has no session token and
// cannot reach the API that mints them, as after an update that started it
// behind its own kill switch with no address for the API. The subscription is
// not in question, so the banner must not say it ran out, and it says what
// gives the internet back meanwhile.
describe('a block held for an unreachable API', () => {
  it('says the server cannot be reached and how to get the internet back', () => {
    const notification = blockedForAnUnreachableApi().getInAppNotification()!;

    expect(notification.title).to.equal('BLOCKING INTERNET');
    expect(notification.subtitle).to.equal(
      'Warren cannot reach its server to get what it connects with, so your traffic stays blocked. It connects by itself once the server answers. Disconnect to use the internet without the VPN meanwhile.',
    );
  });
});
