import { describe, expect, it } from 'vitest';

import {
  isOnboardingPath,
  onboardingStepAfterWelcome,
} from '../../src/renderer/lib/functions/onboarding-route';
import { RoutePath } from '../../src/shared/routes';

describe('isOnboardingPath', () => {
  it('holds for the first step and every later one', () => {
    expect(isOnboardingPath(RoutePath.onboardingWelcome)).toBe(true);
    expect(isOnboardingPath(RoutePath.onboardingPreferences)).toBe(true);
  });

  it('does not hold outside the wizard', () => {
    expect(isOnboardingPath(RoutePath.main)).toBe(false);
    expect(isOnboardingPath('/onboardingx')).toBe(false);
  });
});

describe('onboardingStepAfterWelcome', () => {
  // The backup step of account creation shows the phrase and has the user
  // type three of its words back, right before the wizard opens.
  it('skips the phrase for a wallet created in this session', () => {
    expect(onboardingStepAfterWelcome({ type: 'ok', method: 'new_account' })).toBe(
      RoutePath.onboardingSubscription,
    );
  });

  it('shows the phrase when the wizard is replayed', () => {
    expect(onboardingStepAfterWelcome({ type: 'ok', method: 'existing_account' })).toBe(
      RoutePath.onboardingWallet,
    );
  });
});
