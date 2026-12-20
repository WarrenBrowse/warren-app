import { expect, test } from '@playwright/test';
import { Page } from 'playwright';

import { IGuiSettingsState } from '../../../src/shared/gui-settings-state';
import { RoutePath } from '../../../src/shared/routes';
import { RoutesObjectModel } from '../route-object-models';
import { MockedTestUtils, startMockedApp } from './mocked-utils';

const NEW_PUBKEY = 'wb1234123412341234123412341234123412341234123412';
const RECOVERY_PHRASE =
  'abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about';

const guiSettings = (onboardingPending: boolean): IGuiSettingsState => ({
  preferredLocale: 'en',
  autoConnect: false,
  enableSystemNotifications: true,
  monochromaticIcon: false,
  startMinimized: false,
  unpinnedWindow: false,
  browsedForSplitTunnelingApplications: [],
  changelogDisplayedForVersion: '',
  updateDismissedForVersion: '',
  onboardingPending,
});

let page: Page;
let util: MockedTestUtils;
let routes: RoutesObjectModel;

// On production a wallet created in the app has no time until its first
// purchase, unlike a beta wallet, whose access is granted at creation. That
// purchase used to run through the inherited out-of-time and time-added
// screens, after which the wizard, still owed, opened at its first step and
// showed the recovery phrase again, as if the account had just been created.
test.describe('First purchase of a new account', () => {
  test.beforeAll(async () => {
    ({ page, util } = await startMockedApp());
    routes = new RoutesObjectModel(page, util);

    await util.ipc.guiSettings[''].notify(guiSettings(false));
    await routes.main.waitForRoute();
    await util.ipc.account.device.notify({
      type: 'logged out',
      deviceState: { type: 'logged out' },
    });
    await routes.login.waitForRoute();
  });

  test.afterAll(async () => {
    await util?.closePage();
  });

  test('Should be bought inside the wizard, which then ends on the main view', async () => {
    await util.ipc.account.create.handle(NEW_PUBKEY);
    await util.ipc.account.getWarrenMnemonic.handle(RECOVERY_PHRASE);

    await routes.login.createNewAccount();
    await util.ipc.account.device.notify({
      type: 'logged in',
      deviceState: { type: 'logged in', warrenIdentity: { pubkey: NEW_PUBKEY } },
    });

    await routes.login.confirmBackup();
    await routes.login.answerBackupCheck(RECOVERY_PHRASE);

    await util.expectRoute(RoutePath.onboardingWelcome);

    // The phrase was just typed back: the wizard does not show it again.
    await page.getByTestId('onboarding-welcome-next').click();
    await util.expectRoute(RoutePath.onboardingSubscription);

    // Paid in the browser: the purchase poll credits the wallet.
    await util.ipc.account[''].notify({
      expiry: new Date(Date.now() + 30 * 24 * 60 * 60 * 1000).toISOString(),
    });
    await util.expectRoute(RoutePath.onboardingPreferences);

    // The window sat hidden while the user paid: the reset that follows
    // must leave the user on the step they reached.
    await util.ipc.navigation.reset.notify();
    await util.expectRoute(RoutePath.onboardingPreferences);

    await page.getByTestId('onboarding-preferences-next').click();
    await util.expectRoute(RoutePath.onboardingDone);
    await page.getByTestId('onboarding-done-finish').click();
    await util.expectRoute(RoutePath.main);

    // Nothing of the first purchase may open a screen after the wizard.
    await page.waitForTimeout(1000);
    expect(await util.getCurrentRoute()).toBe(RoutePath.main);
  });
});
