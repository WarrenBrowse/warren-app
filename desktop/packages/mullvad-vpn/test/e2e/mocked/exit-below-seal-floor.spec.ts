import { expect, test } from '@playwright/test';
import fs from 'fs';
import { po } from 'gettext-parser';
import path from 'path';
import { Page } from 'playwright';

import {
  AuthFailedError,
  ErrorStateCause,
  TunnelState,
} from '../../../src/shared/daemon-rpc-types';
import { RoutesObjectModel } from '../route-object-models';
import { MockedTestUtils, startMockedApp } from './mocked-utils';

let page: Page;
let util: MockedTestUtils;

const LOCALES_DIR = path.resolve(import.meta.dirname, '../../../locales');
const SCREENSHOTS =
  process.env.EXIT_BELOW_SEAL_FLOOR_SCREENSHOTS ?? 'test-results/exit-below-seal-floor';
const MESSAGE =
  'This server must be updated before you can connect to it: it does not offer quantum-resistant encryption.';

function translated(locale: string): string {
  if (locale === 'en') {
    return MESSAGE;
  }
  const parsed = po.parse(fs.readFileSync(path.join(LOCALES_DIR, locale, 'messages.po')));
  const msgstr = parsed.translations['auth-failure']?.[MESSAGE]?.msgstr[0];
  expect(msgstr, `${locale} translates the exit-below-floor reason`).toBeTruthy();
  return msgstr!;
}

const blocked = {
  state: 'error',
  details: {
    cause: ErrorStateCause.authFailed,
    authFailedError: AuthFailedError.exitBelowSealFloor,
  },
} as TunnelState;

// The daemon blocks with this cause when the exit the user chose offers no
// post-quantum seal and no other exit can take its place: the main view names
// it, in the catalog's words. Screenshots land in
// <EXIT_BELOW_SEAL_FLOOR_SCREENSHOTS>/<locale>.png.
for (const locale of (process.env.EXIT_BELOW_SEAL_FLOOR_LOCALES ?? 'en').split(',')) {
  test.describe(`Exit below the seal floor (${locale})`, () => {
    test.beforeAll(async () => {
      process.env.WARREN_E2E_LOCALE = locale;
      ({ page, util } = await startMockedApp());
      delete process.env.WARREN_E2E_LOCALE;
      const routes = new RoutesObjectModel(page, util);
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
    });

    test.afterAll(async () => {
      await util?.closePage();
    });

    test('says this exit must be updated', async () => {
      await util.ipc.tunnel[''].notify(blocked);
      await expect(page.getByText(translated(locale))).toBeVisible();
      await page.screenshot({ path: `${SCREENSHOTS}/${locale}.png` });
    });
  });
}
