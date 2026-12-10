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

// The informal pronouns, the verb forms that go with du, and the informal imperatives the German
// catalogs of the three platforms have used, the same list as the Android and iOS tests. Each
// imperative is a form no string needs in another sense, which is why the noun Versuche is told
// apart by the "es" of "versuche es erneut". The boundaries are Unicode letters: `\b` does not
// count ü or ö as one, and missed "überprüfe".
const INFORMAL_GERMAN = new RegExp(
  '(?<!\\p{L})(' +
    [
      'du|dich|dir|dein|deine|deinen|deinem|deiner|deines|euch|euer|eure|euren|eurem|eurer|eures',
      'hast|bist|kannst|willst|musst|möchtest',
      'gib|tippe|speichere|bestätige|versuche es|prüfe|überprüfe|schreibe|schreib|bewahre|wähle',
      'verbinde|leite|richte|kaufe|starte|aktiviere|aktualisiere|öffne|melde|warte|wende|lies',
      'kopiere|entferne|schalte|trenne|erreiche|sende|fordere|setze|lege|lehne|begrenze|beginne',
      'erfahre|werde',
      'nutze|wechsle|lass|löse|klicke|drücke|ändere|füge|probiere|vergiss',
    ].join('|') +
    ')(?!\\p{L})',
  'iu',
);

// The app speaks to the user in one register, the Sie of the Android and iOS catalogs. A du on the
// forum screens beside a Sie on the phrase screens read as two apps until 2026-12-10.
describe('the German catalog', () => {
  it('addresses the user with "Sie" in every string', () => {
    const german = entries('de');
    const offenders = german
      .filter((entry) => INFORMAL_GERMAN.test(entry.msgstr))
      .map((entry) => `${entry.context} | ${entry.msgid} | ${entry.msgstr}`);

    expect(german.length).toBeGreaterThan(500);
    expect(offenders).toEqual([]);
  });
});

describe('the German phrase screens', () => {
  it('name the phrase Wiederherstellungsphrase wherever a string names it', () => {
    const offenders = entries('de')
      .filter((entry) => NAMES_THE_PHRASE.test(entry.msgid))
      .filter((entry) => !entry.msgstr.includes('Wiederherstellungsphrase'))
      .map((entry) => `${entry.context} | ${entry.msgid} | ${entry.msgstr}`);

    expect(offenders).toEqual([]);
  });
});
