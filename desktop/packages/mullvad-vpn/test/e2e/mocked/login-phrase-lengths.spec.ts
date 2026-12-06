import { expect, test } from '@playwright/test';
import fs from 'fs';
import { po } from 'gettext-parser';
import path from 'path';
import { Locator, Page } from 'playwright';

import { RoutesObjectModel } from '../route-object-models';
import { MockedTestUtils, startMockedApp } from './mocked-utils';

// A new wallet is drawn on 24 words and a wallet created on 12 keeps them, so the screens that
// show a phrase and the one that takes it are rendered here at both lengths. Twice the words on
// the same window is where long copy pushes the button that goes on out of reach, so the default
// run takes the catalogs with the longest sentences and one that reads right to left.
// PHRASE_LOCALES=all renders every catalog, and screenshots land in
// <PHRASE_SCREENSHOTS>/<locale>/ for whoever changes the copy or the grid.
const SCREENSHOTS = process.env.PHRASE_SCREENSHOTS ?? 'test-results/phrase-lengths';
const LOCALES_DIR = path.resolve(import.meta.dirname, '../../../locales');
const ALL_LOCALES = fs
  .readdirSync(LOCALES_DIR)
  .filter((entry) => fs.statSync(path.join(LOCALES_DIR, entry)).isDirectory());
const requested = process.env.PHRASE_LOCALES ?? 'de,ru,fi,ar,my';
const LOCALES = requested === 'all' ? ALL_LOCALES : requested.split(',');

const NEW_PUBKEY = 'wb1234123412341234123412341234123412341234123412';
// Eight letters is the longest word of the list, so these phrases are the widest a grid holds.
const PHRASE_24 =
  'absolute umbrella accident aircraft alphabet announce approve argument attitude audience bachelor boundary business calendar champion children clinical creature daughter decorate dinosaur discover envelope evidence';
const PHRASE_12 = PHRASE_24.split(' ').slice(0, 12).join(' ');

function catalog(locale: string) {
  const parsed = po.parse(fs.readFileSync(path.join(LOCALES_DIR, locale, 'messages.po')));
  return (context: string, msgid: string) => {
    const msgstr = parsed.translations[context]?.[msgid]?.msgstr[0];
    expect(msgstr, `${locale} translates "${msgid}"`).toBeTruthy();
    return msgstr!;
  };
}

// The words that do not fit their cell, or stick out of the grid.
function clippedWords(grid: Locator): Promise<string[]> {
  return grid.evaluate((element) => {
    const bounds = element.getBoundingClientRect();
    return Array.from(element.children)
      .filter((cell) => {
        const box = cell.getBoundingClientRect();
        return (
          cell.scrollWidth > cell.clientWidth ||
          box.left < bounds.left ||
          box.right > bounds.right ||
          box.top < bounds.top ||
          box.bottom > bounds.bottom
        );
      })
      .map((cell) => cell.textContent ?? '');
  });
}

for (const locale of LOCALES) {
  test.describe(`Recovery phrase screens in ${locale}`, () => {
    let page: Page;
    let util: MockedTestUtils;
    let routes: RoutesObjectModel;
    const t = catalog(locale);
    const shot = (name: string) =>
      page.screenshot({ path: `${SCREENSHOTS}/${locale}/${name}.png` });

    test.beforeEach(async () => {
      process.env.WARREN_E2E_LOCALE = locale;
      ({ page, util } = await startMockedApp());
      delete process.env.WARREN_E2E_LOCALE;
      routes = new RoutesObjectModel(page, util);
      await util.ipc.guiSettings[''].notify({
        preferredLocale: 'system',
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
      await util.ipc.account.device.notify({
        type: 'logged out',
        deviceState: { type: 'logged out' },
      });
      await routes.login.waitForRoute();
    });

    test.afterEach(async () => {
      await util?.closePage();
    });

    for (const [length, phrase] of [
      [12, PHRASE_12],
      [24, PHRASE_24],
    ] as const) {
      test(`shows a new ${length}-word phrase whole, with the way on and the way back within reach`, async () => {
        await util.ipc.account.create.handle(NEW_PUBKEY);
        await util.ipc.account.getWarrenMnemonic.handle(phrase);
        await routes.login.createNewAccount();
        await util.ipc.account.device.notify({
          type: 'logged in',
          deviceState: { type: 'logged in', warrenIdentity: { pubkey: NEW_PUBKEY } },
        });

        const grid = routes.login.selectors.mnemonicGrid();
        await expect(grid).toBeVisible();
        await expect(grid.locator('> *')).toHaveCount(length);
        expect(await clippedWords(grid)).toEqual([]);
        await expect(grid).toBeInViewport({ ratio: 1 });
        await shot(`backup-${length}`);

        // A wheel moves only what the user can scroll: a step taller than a window that does
        // not scroll leaves these two below its edge.
        await grid.hover();
        await page.mouse.wheel(0, 4000);
        await expect(routes.login.selectors.backupContinueButton()).toBeInViewport({ ratio: 1 });
        await expect(routes.login.selectors.backupBackButton()).toBeInViewport({ ratio: 1 });
        await shot(`backup-${length}-end`);
      });

      test(`takes a ${length}-word phrase in a field that shows all of it`, async () => {
        await expect(routes.login.selectors.restoreButton()).toHaveText(
          t('login-view', 'I already have a recovery phrase'),
        );
        await routes.login.startRestore();
        await expect(
          page.getByText(
            t('login-view', 'A phrase that has no Warren account yet opens a new one.'),
          ),
        ).toBeVisible();

        await routes.login.fillRecoveryPhrase(phrase);
        await expect(page.getByTestId('mnemonic-word-count')).toHaveText(
          `${length} / ${length} ${t('keys-view', 'words')}`,
        );
        const field = await routes.login.selectors
          .restoreInput()
          .evaluate((element) => [element.scrollHeight, element.clientHeight]);
        expect(field[0]).toBeLessThanOrEqual(field[1]);
        await expect(routes.login.selectors.restoreSubmitButton()).toBeEnabled();
        await expect(routes.login.selectors.restoreSubmitButton()).toBeInViewport({ ratio: 1 });
        await shot(`restore-${length}`);
      });
    }
  });
}
