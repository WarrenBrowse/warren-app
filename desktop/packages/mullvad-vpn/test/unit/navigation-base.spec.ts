import { describe, expect, it } from 'vitest';

import { getNavigationBase } from '../../src/renderer/lib/functions/navigation-base';
import { LoginState } from '../../src/renderer/redux/account/reducers';
import { RoutePath } from '../../src/shared/routes';

const okLogin: LoginState = {
  type: 'ok',
  method: 'existing_account',
};

describe('getNavigationBase Warren onboarding redirect', () => {
  it('routes a logged-in user with a pending onboarding to the onboarding wizard', () => {
    const path = getNavigationBase(true, okLogin, true);
    expect(path).toBe(RoutePath.onboardingWelcome);
  });

  it('routes a logged-in user with no pending onboarding to main', () => {
    const path = getNavigationBase(true, okLogin, false);
    expect(path).toBe(RoutePath.main);
  });

  // The wizard walks a user through minting a wallet and buying a plan. An
  // identity restored from a recovery phrase already has both, and nothing in
  // the restore path marks the onboarding pending, so it must land on main.
  it('routes a restored account to main, since only account creation marks the onboarding pending', () => {
    const path = getNavigationBase(true, okLogin, undefined);
    expect(path).toBe(RoutePath.main);
  });

  it('does not redirect the login screen when the daemon is not connected, even with a pending onboarding', () => {
    const path = getNavigationBase(false, okLogin, true);
    expect(path).toBe(RoutePath.launch);
  });

  it('does not redirect to onboarding when the user is not logged in yet (logging-in state should still land on login flow)', () => {
    const path = getNavigationBase(true, { type: 'logging in', method: 'existing_account' }, true);
    expect(path).toBe(RoutePath.login);
  });

  // On production a created wallet has no time until it buys some, and the
  // wizard has its own step for that purchase. Routing it to the inherited
  // out-of-time screen first ran a second first-run flow, after which the
  // wizard, still owed, started over and showed the recovery phrase again.
  it('routes a new account to the wizard before it has bought any time', () => {
    const expiredLogin: LoginState = { type: 'ok', method: 'new_account', expiredState: 'expired' };
    const path = getNavigationBase(true, expiredLogin, true);
    expect(path).toBe(RoutePath.onboardingWelcome);
  });

  it('keeps a wizard that is owed in front of the time-added screen', () => {
    const fundedLogin: LoginState = {
      type: 'ok',
      method: 'new_account',
      expiredState: 'time_added',
    };
    const path = getNavigationBase(true, fundedLogin, true);
    expect(path).toBe(RoutePath.onboardingWelcome);
  });

  it('routes an account out of time to the expired screen once no wizard is owed', () => {
    const expiredLogin: LoginState = {
      type: 'ok',
      method: 'existing_account',
      expiredState: 'expired',
    };
    const path = getNavigationBase(true, expiredLogin, false);
    expect(path).toBe(RoutePath.expired);
  });
});

// The window's initial state reports the daemon channel as connected even when
// the bootstrap was refused, because the refusal arrives over that same channel.
// A second account on a machine whose Warren another account set up then met the
// welcome screen, and its recovery phrase was answered "invalid" when the daemon
// had refused the account (forum topic 246, reproduced on Ubuntu 24.04).
describe('getNavigationBase when the daemon refuses this account', () => {
  it('keeps a refused account on the launch view, which says why', () => {
    const path = getNavigationBase(
      true,
      { type: 'none', deviceRevoked: false },
      undefined,
      'ownedByAnotherAccount',
    );
    expect(path).toBe(RoutePath.launch);
  });

  it('leaves the launch view once the refusal is lifted', () => {
    const path = getNavigationBase(true, { type: 'none', deviceRevoked: false }, undefined, null);
    expect(path).toBe(RoutePath.login);
  });
});
