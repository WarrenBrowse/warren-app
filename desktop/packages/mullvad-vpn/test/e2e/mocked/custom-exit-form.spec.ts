import { expect, test } from '@playwright/test';
import fs from 'fs';
import { po } from 'gettext-parser';
import path from 'path';
import { Page } from 'playwright';

import {
  getDefaultRelaySettingsNormal,
  getDefaultSettings,
} from '../../../src/main/default-settings';
import {
  ErrorStateCause,
  ITunnelEndpoint,
  TunnelParameterError,
  TunnelState,
} from '../../../src/shared/daemon-rpc-types';
import { RoutePath } from '../../../src/shared/routes';
import { RoutesObjectModel } from '../route-object-models';
import { MockedTestUtils, startMockedApp } from './mocked-utils';

let page: Page;
let util: MockedTestUtils;
let routes: RoutesObjectModel;

const LOCALES_DIR = path.resolve(import.meta.dirname, '../../../locales');
const SCREENSHOTS = process.env.CUSTOM_EXIT_SCREENSHOTS ?? 'test-results/custom-exit-form';

const EXIT_STRING = 'Exit string';
const NAME = 'Name (optional)';
const BELOW_FLOOR =
  'Your custom exit does not offer quantum-resistant encryption. Update its server, then paste the exit string it prints.';

function translated(locale: string, context: string, msgid: string): string {
  if (locale === 'en') {
    return msgid;
  }
  const parsed = po.parse(fs.readFileSync(path.join(LOCALES_DIR, locale, 'messages.po')));
  const msgstr = parsed.translations[context]?.[msgid]?.msgstr[0];
  expect(msgstr, `${locale} translates "${msgid}"`).toBeTruthy();
  return msgstr!;
}

const belowFloor = {
  state: 'error',
  details: {
    cause: ErrorStateCause.tunnelParameterError,
    parameterError: TunnelParameterError.customExitBelowSealFloor,
  },
} as TunnelState;

// A custom exit that is on shows its form on a release build, with the exit
// string field in place of the separate keys, and a custom exit below the
// seal floor blocks with a banner naming the remedy. Screenshots land in
// <CUSTOM_EXIT_SCREENSHOTS>/<locale>-*.png.
for (const locale of (process.env.CUSTOM_EXIT_LOCALES ?? 'en').split(',')) {
  test.describe(`Custom exit form (${locale})`, () => {
    test.beforeAll(async () => {
      process.env.WARREN_E2E_LOCALE = locale;
      ({ page, util } = await startMockedApp());
      delete process.env.WARREN_E2E_LOCALE;
      routes = new RoutesObjectModel(page, util);
      await util.ipc.guiSettings[''].notify({
        preferredLocale: locale,
        enableSystemNotifications: true,
        autoConnect: false,
        monochromaticIcon: false,
        startMinimized: false,
        unpinnedWindow: true,
        browsedForSplitTunnelingApplications: [],
        changelogDisplayedForVersion: '',
        updateDismissedForVersion: '',
        onboardingPending: false,
      });
      await routes.main.waitForRoute();
      // The route helpers find their buttons by English name.
      await page.locator(`button[aria-label="${translated(locale, '', 'Settings')}"]`).click();
      await util.expectRoute(RoutePath.settings);
      await page
        .getByRole('button', { name: translated(locale, 'settings-view', 'VPN settings') })
        .click();
      await util.expectRoute(RoutePath.vpnSettings);
      const settings = getDefaultSettings();
      await util.ipc.settings[''].notify({
        ...settings,
        // A country picked in the list, which a custom exit bypasses.
        relaySettings: {
          normal: { ...getDefaultRelaySettingsNormal(), location: { only: { country: 'fr' } } },
        },
        warrenCustomExit: {
          ...settings.warrenCustomExit,
          enabled: true,
          endpoint: '203.0.113.5:443',
          label: 'Home',
        },
      });
    });

    test.afterAll(async () => {
      await util?.closePage();
    });

    test('asks for the exit string and no separate key', async () => {
      const exitString = page.getByText(translated(locale, 'vpn-settings-view', EXIT_STRING), {
        exact: true,
      });
      await exitString.scrollIntoViewIfNeeded();
      await expect(exitString).toBeVisible();
      await expect(page.getByText('X25519', { exact: false })).toHaveCount(0);
      await page.screenshot({ path: `${SCREENSHOTS}/${locale}-exit-string.png` });

      const name = page.getByText(translated(locale, 'vpn-settings-view', NAME), { exact: true });
      await name.scrollIntoViewIfNeeded();
      await expect(name).toBeVisible();
      await page.screenshot({ path: `${SCREENSHOTS}/${locale}-name.png` });
    });

    test('names the remedy when the custom exit is below the seal floor', async () => {
      await page.getByRole('button', { name: translated(locale, '', 'Back'), exact: true }).click();
      await util.expectRoute(RoutePath.settings);
      await page
        .getByRole('button', { name: translated(locale, '', 'Close'), exact: true })
        .click();
      await util.expectRoute(RoutePath.main);
      await util.ipc.tunnel[''].notify(belowFloor);
      await expect(page.getByText(translated(locale, 'notifications', BELOW_FLOOR))).toBeVisible();
      await page.screenshot({ path: `${SCREENSHOTS}/${locale}-below-floor.png` });
    });

    // The daemon reports a custom exit with no country, named by the label its
    // owner typed, which the form promises "while you are connected to it".
    test('names the custom exit on the home screen, with no flag of the list pick', async () => {
      const endpoint: ITunnelEndpoint = {
        address: '203.0.113.5:443',
        protocol: 'udp',
        quantumResistant: true,
        daita: false,
        tunnelType: 'warren',
      };
      await util.ipc.tunnel[''].notify({
        state: 'connected',
        details: {
          endpoint,
          location: {
            country: '',
            latitude: 0,
            longitude: 0,
            mullvadExitIp: true,
            hostname: 'Home',
          },
        },
        featureIndicators: undefined,
      });
      const row = page.getByRole('button', {
        name: translated(
          locale,
          'accessibility',
          'Select location. Current location is %(location)s',
        ).replace('%(location)s', 'Home'),
      });
      await expect(row).toBeVisible();
      await expect(row.locator('img')).toHaveCount(0);
      await page.screenshot({ path: `${SCREENSHOTS}/${locale}-home.png` });
    });
  });
}
