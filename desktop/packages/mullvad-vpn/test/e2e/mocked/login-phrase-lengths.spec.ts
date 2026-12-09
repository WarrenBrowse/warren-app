import { expect, test } from '@playwright/test';
import fs from 'fs';
import { po } from 'gettext-parser';
import path from 'path';
import { Locator, Page } from 'playwright';
import { sprintf } from 'sprintf-js';

import { RoutePath } from '../../../src/shared/routes';
import { RoutesObjectModel } from '../route-object-models';
import { MockedTestUtils, startMockedApp } from './mocked-utils';

// A new wallet is drawn on 24 words and a wallet created on 12 keeps them, so the screens that
// show a phrase and the ones that take it are rendered here at both lengths. Twice the words on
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
// Every word is an English BIP-39 word, since the restore holds a phrase with a word of no list.
const PHRASE_24 =
  'mushroom umbrella accident tomorrow cinnamon announce cupboard document attitude hedgehog bachelor midnight business mosquito champion mountain kangaroo remember daughter decorate dinosaur discover envelope evidence';
const PHRASE_12 = PHRASE_24.split(' ').slice(0, 12).join(' ');

// English is the source language and has no catalog of its own.
function catalog(locale: string) {
  if (locale === 'en') {
    return (_context: string, msgid: string) => msgid;
  }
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

// The button that goes on sits in a footer pinned under the scrolling content: in view as the
// screen opens, and still in view once the content is scrolled to its end.
async function expectPinned(page: Page, content: Locator, ...actions: Locator[]) {
  for (const action of actions) {
    await expect(action).toBeInViewport({ ratio: 1 });
  }
  await content.hover();
  await page.mouse.wheel(0, 4000);
  for (const action of actions) {
    await expect(action).toBeInViewport({ ratio: 1 });
  }
}

// A long word of a title or a sentence breaks at the language's hyphenation points, so the
// document carries the catalog's language and the text asks for hyphenation. The words of a
// phrase never break: a hyphen in one would read as part of it.
async function expectHyphenated(page: Page, locale: string, ...texts: Locator[]) {
  expect(await page.evaluate(() => document.documentElement.lang)).toBe(locale);
  for (const text of texts) {
    expect(await text.evaluate((element) => getComputedStyle(element).hyphens)).toBe('auto');
  }
}

async function expectPhraseUnbroken(phrase: Locator) {
  expect(await phrase.evaluate((element) => getComputedStyle(element).hyphens)).toBe('none');
}

for (const locale of LOCALES) {
  test.describe(`Recovery phrase screens in ${locale}`, () => {
    let page: Page;
    let util: MockedTestUtils;
    let routes: RoutesObjectModel;
    const t = catalog(locale);
    const shot = (name: string) =>
      page.screenshot({ path: `${SCREENSHOTS}/${locale}/${name}.png` });

    async function start(onboardingPending = false) {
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
        onboardingPending,
      });
    }

    async function startLoggedOut() {
      await start();
      await routes.main.waitForRoute();
      await util.ipc.account.device.notify({
        type: 'logged out',
        deviceState: { type: 'logged out' },
      });
      await routes.login.waitForRoute();
    }

    async function createAccount(phrase: string) {
      await util.ipc.account.create.handle(NEW_PUBKEY);
      await util.ipc.account.getWarrenMnemonic.handle(phrase);
      await routes.login.createNewAccount();
      await util.ipc.account.device.notify({
        type: 'logged in',
        deviceState: { type: 'logged in', warrenIdentity: { pubkey: NEW_PUBKEY } },
      });
    }

    async function openKeys(phrase: string) {
      await start();
      await routes.main.waitForRoute();
      await util.ipc.account.getWarrenMnemonic.handle(phrase);
      await page.getByRole('button', { name: t('', 'Account settings') }).click();
      await util.expectRoute(RoutePath.account);
      await page.getByText(t('account-view', 'View recovery phrase')).click();
      await util.expectRoute(RoutePath.keys);
    }

    test.afterEach(async () => {
      await util?.closePage();
    });

    for (const [length, phrase] of [
      [12, PHRASE_12],
      [24, PHRASE_24],
    ] as const) {
      test(`shows a new ${length}-word phrase whole, with the way on and the way back within reach`, async () => {
        await startLoggedOut();
        await createAccount(phrase);

        const grid = routes.login.selectors.mnemonicGrid();
        await expect(grid).toBeVisible();
        await expect(grid.locator('> *')).toHaveCount(length);
        expect(await clippedWords(grid)).toEqual([]);
        await expect(grid).toBeInViewport({ ratio: 1 });
        await shot(`backup-${length}`);

        await expectPinned(
          page,
          grid,
          routes.login.selectors.backupContinueButton(),
          routes.login.selectors.backupBackButton(),
        );
        await shot(`backup-${length}-end`);
        await expectHyphenated(page, locale, routes.login.selectors.header());
        await expectPhraseUnbroken(grid);
      });

      test(`asks back words of a new ${length}-word phrase with the way on within reach`, async () => {
        await startLoggedOut();
        await createAccount(phrase);
        await routes.login.confirmBackup();

        const firstWord = routes.login.selectors.backupCheckWord(0);
        await expect(firstWord).toBeVisible();
        await shot(`backup-check-${length}`);
        await expectPinned(
          page,
          firstWord,
          routes.login.selectors.backupCheckContinueButton(),
          routes.login.selectors.backupCheckBackButton(),
        );
        await expectHyphenated(page, locale, routes.login.selectors.header());
      });

      test(`takes a ${length}-word phrase in a field that shows all of it`, async () => {
        await startLoggedOut();
        await expect(routes.login.selectors.restoreButton()).toHaveText(
          t('login-view', 'I already have a recovery phrase'),
        );
        await routes.login.startRestore();
        const intro = page.getByText(
          t('login-view', 'A phrase that has no Warren account yet opens a new one.'),
        );
        await expect(intro).toBeVisible();

        await routes.login.fillRecoveryPhrase(phrase);
        await expect(page.getByTestId('mnemonic-word-count')).toHaveText(
          `${length} / ${length} ${t('keys-view', 'words')}`,
        );
        const field = await routes.login.selectors
          .restoreInput()
          .evaluate((element) => [element.scrollHeight, element.clientHeight]);
        expect(field[0]).toBeLessThanOrEqual(field[1]);
        await expect(routes.login.selectors.restoreSubmitButton()).toBeEnabled();
        await shot(`restore-${length}`);
        await expectPinned(
          page,
          routes.login.selectors.restoreInput(),
          routes.login.selectors.restoreSubmitButton(),
          routes.login.selectors.restoreBackButton(),
        );
        await expectHyphenated(page, locale, routes.login.selectors.header(), intro);
        await expectPhraseUnbroken(routes.login.selectors.restoreInput());
      });

      test(`shows the ${length}-word phrase again in the wizard with the way on within reach`, async () => {
        await start(true);
        await util.ipc.account.getWarrenMnemonic.handle(phrase);
        await util.expectRoute(RoutePath.onboardingWelcome);
        await page.getByTestId('onboarding-welcome-next').click();
        await util.expectRoute(RoutePath.onboardingWallet);

        const grid = page.getByTestId('onboarding-mnemonic-grid');
        await expect(grid.locator('> *')).toHaveCount(length);
        expect(await clippedWords(grid)).toEqual([]);
        await shot(`onboarding-wallet-${length}`);
        await expectPinned(page, grid, page.getByTestId('onboarding-wallet-confirm'));
        await shot(`onboarding-wallet-${length}-end`);
        await expectHyphenated(
          page,
          locale,
          page.getByTestId('onboarding-title'),
          page.getByText(
            t(
              'warren-onboarding',
              'Write down these words in order and keep them somewhere safe. They are the only way to restore your subscription if you lose access to this device.',
            ),
          ),
        );
        await expectPhraseUnbroken(grid);
      });

      test(`reveals the ${length}-word phrase in the settings with the way on within reach`, async () => {
        await openKeys(phrase);
        await page.getByRole('button', { name: t('keys-view', 'Reveal mnemonic') }).click();

        const grid = page.getByTestId('keys-mnemonic-grid');
        await expect(grid.locator('> *')).toHaveCount(length);
        expect(await clippedWords(grid)).toEqual([]);
        await shot(`keys-${length}`);
        await expectPinned(page, grid, page.getByTestId('keys-done'));
        await shot(`keys-${length}-end`);
        await expectHyphenated(page, locale, page.getByTestId('keys-title'));
        await expectPhraseUnbroken(grid);
      });

      test(`takes a ${length}-word phrase from the settings with the way on within reach`, async () => {
        await openKeys(phrase);
        await page.getByRole('button', { name: t('keys-view', 'Restore from mnemonic') }).click();
        await util.expectRoute(RoutePath.restoreKeys);

        const input = page.getByTestId('keys-restore-input');
        await input.fill(phrase);
        await expect(page.getByTestId('mnemonic-word-count')).toHaveText(
          `${length} / ${length} ${t('keys-view', 'words')}`,
        );
        await shot(`keys-restore-${length}`);
        await expectPinned(page, input, page.getByTestId('keys-restore-submit'));
        await shot(`keys-restore-${length}-end`);
        await expectHyphenated(page, locale, page.getByTestId('keys-title'));
        await expectPhraseUnbroken(input);
      });
    }

    // A word no BIP-39 list holds is named by its place once it is complete (whitespace after
    // it, or the field left), and the restore waits for it; the word being typed is left alone.
    async function expectMisspellingHeld(input: Locator, submit: Locator, screen: string) {
      // The public BIP-39 test phrase: the layout phrases above hold words of no list.
      const words = [...Array<string>(11).fill('abandon'), 'about'];
      words[2] = 'abandn';
      const message = page.getByText(
        sprintf(
          t(
            'warren-mnemonic',
            'Word %(position)d is not a recovery phrase word. Check its spelling.',
          ),
          { position: 3 },
        ),
      );

      await input.fill(words.slice(0, 3).join(' '));
      await expect(message).toHaveCount(0);
      await expect(input).not.toHaveAttribute('aria-invalid', 'true');

      await input.fill(words.join(' '));
      await expect(message).toBeVisible();
      await expect(message).toBeInViewport({ ratio: 1 });
      await expect(input).toHaveAttribute('aria-invalid', 'true');
      await expect(submit).toBeDisabled();
      await shot(`${screen}-word-invalid`);

      await input.fill(`${words.slice(0, 2).join(' ')} abandon`);
      await input.blur();
      await expect(message).toHaveCount(0);

      await input.fill(`${words.slice(0, 2).join(' ')} abandn`);
      await input.blur();
      await expect(message).toBeVisible();
      await expect(submit).toBeDisabled();
    }

    test('names a misspelled word by its place and holds the restore', async () => {
      await startLoggedOut();
      await routes.login.startRestore();
      await expectMisspellingHeld(
        routes.login.selectors.restoreInput(),
        routes.login.selectors.restoreSubmitButton(),
        'restore',
      );
    });

    test('names a misspelled word by its place and holds the restore from the settings', async () => {
      await openKeys(PHRASE_12);
      await page.getByRole('button', { name: t('keys-view', 'Restore from mnemonic') }).click();
      await util.expectRoute(RoutePath.restoreKeys);
      await page.getByRole('checkbox').click();
      await expectMisspellingHeld(
        page.getByTestId('keys-restore-input'),
        page.getByTestId('keys-restore-submit'),
        'keys-restore',
      );
    });
  });
}
