import fs from 'fs';
import { po } from 'gettext-parser';
import path from 'path';
import { describe, expect, it } from 'vitest';

const LOCALES_DIR = path.resolve(import.meta.dirname, '../../locales');

type Entry = { context: string; msgid: string; msgstr: string };

function entries(locale: string): Entry[] {
  const parsed = po.parse(fs.readFileSync(path.join(LOCALES_DIR, locale, 'messages.po')));
  return Object.entries(parsed.translations).flatMap(([context, messages]) =>
    Object.values(messages)
      .filter((entry) => entry.msgid !== '')
      .map((entry) => ({ context, msgid: entry.msgid, msgstr: entry.msgstr.join('') })),
  );
}

// The contexts of the screens that create, check, show and take a recovery phrase.
const PHRASE_SCREEN_CONTEXTS = ['login-view', 'keys-view', 'warren-mnemonic', 'warren-onboarding'];
const NAMES_THE_PHRASE = /recovery phrase|mnemonic|my phrase/i;

// One user reads one name for the one secret of their account, the one the zh-Hant catalogs of
// every platform agreed on.
describe('the zh-Hant name of the recovery phrase', () => {
  it('is 復原短語 wherever a string names the phrase, never 助記詞 or 復原片語', () => {
    const offenders = entries('zh-TW')
      .filter((entry) => NAMES_THE_PHRASE.test(entry.msgid))
      .filter((entry) => !entry.msgstr.includes('復原短語') || /助記詞|復原片語/.test(entry.msgstr))
      .map((entry) => `${entry.context} | ${entry.msgid} | ${entry.msgstr}`);

    expect(offenders).toEqual([]);
  });
});

// The Japanese catalogs of the three platforms name the phrase リカバリーフレーズ, the wallet
// industry's term; 復元フレーズ crept into a few strings and read as a second secret.
describe('the Japanese name of the recovery phrase', () => {
  it('is リカバリーフレーズ wherever a string names the phrase, never 復元フレーズ', () => {
    const offenders = entries('ja')
      .filter(
        (entry) =>
          (NAMES_THE_PHRASE.test(entry.msgid) && !entry.msgstr.includes('リカバリーフレーズ')) ||
          entry.msgstr.includes('復元フレーズ'),
      )
      .map((entry) => `${entry.context} | ${entry.msgid} | ${entry.msgstr}`);

    expect(offenders).toEqual([]);
  });
});

// The German catalog addresses the user formally almost everywhere, so the phrase screens do too.
const INFORMAL_GERMAN = /\b(du|dich|dir|dein\w*|euch|euer\w*)\b/i;

describe('the German phrase screens', () => {
  it('address the user with "Sie"', () => {
    const offenders = entries('de')
      .filter(
        (entry) =>
          PHRASE_SCREEN_CONTEXTS.includes(entry.context) || NAMES_THE_PHRASE.test(entry.msgid),
      )
      .filter((entry) => INFORMAL_GERMAN.test(entry.msgstr))
      .map((entry) => `${entry.context} | ${entry.msgid} | ${entry.msgstr}`);

    expect(offenders).toEqual([]);
  });

  it('name the phrase Wiederherstellungsphrase wherever a string names it', () => {
    const offenders = entries('de')
      .filter((entry) => NAMES_THE_PHRASE.test(entry.msgid))
      .filter((entry) => !entry.msgstr.includes('Wiederherstellungsphrase'))
      .map((entry) => `${entry.context} | ${entry.msgid} | ${entry.msgstr}`);

    expect(offenders).toEqual([]);
  });
});
