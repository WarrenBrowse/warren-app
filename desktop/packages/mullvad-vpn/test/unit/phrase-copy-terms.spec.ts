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

// Whole words, case aside, each group a run of `|`-separated forms. The boundaries are Unicode
// letters: `\b` does not count ü, ö or ț as one, and missed "überprüfe".
function words(groups: string[]): RegExp {
  return new RegExp('(?<!\\p{L})(' + groups.join('|') + ')(?!\\p{L})', 'iu');
}

// The informal pronouns, the verb forms that go with du, and the informal imperatives the German
// catalogs of the three platforms have used, the same list as the Android and iOS tests. Each
// imperative is a form no string needs in another sense, which is why the noun Versuche is told
// apart by the "es" of "versuche es erneut".
const INFORMAL_GERMAN = words([
  'du|dich|dir|dein|deine|deinen|deinem|deiner|deines',
  'euch|euer|eure|euren|eurem|eurer|eures',
  'hast|bist|kannst|willst|musst|möchtest',
  'gib|tippe|speichere|bestätige|versuche es|prüfe|überprüfe|schreibe|schreib|bewahre',
  'wähle|verbinde|leite|richte|kaufe|starte|aktiviere|aktualisiere|öffne|melde|warte',
  'wende|lies|kopiere|entferne|schalte|trenne|erreiche|sende|fordere|setze|lege|lehne',
  'begrenze|beginne|erfahre|werde|nutze|wechsle|lass|löse|klicke|drücke|ändere|füge',
  'probiere|vergiss',
]);

// The formal pronouns: every formal Dutch sentence says u or uw. A u after a number is an hour
// ("24 u"), which stays.
const FORMAL_DUTCH = /(?<!\p{L})(?<!\d )(u|uw|uzelf)(?!\p{L})/iu;

// Usted, and the formal imperatives the Spanish catalogs have used. A bare formal imperative is
// also a third person subjunctive ("cuando el dispositivo se desconecte", "permite que la
// aplicación elija"), so the list holds the forms with an attached pronoun, which only an
// imperative takes, and the few bare ones no string uses in the third person.
const FORMAL_SPANISH = words([
  'usted|ustedes|haga clic|intente|introduzca|pulse|toque',
  'inténtelo|infórmelo|asegúrese|conéctese|desconéctese|reconéctese|póngase',
  'actívelo|desactívelo|habilítelo|deshabilítela|cámbielo|quítelo|déjelo',
  'configúrelo|úselo|corríjalo|anótelas|guárdelas|ciérrela',
]);

// The informal pronouns and possessives, the verb forms that go with tu, and the informal
// imperatives no string needs as a third person: "încearcă" alone is also what Warren does
// ("Warren încearcă în continuare").
const INFORMAL_ROMANIAN = words([
  'tu|te|ți|îți|ție|tău|ta|tale|tăi|poți|vrei|ești|fii|introdu',
  'încearcă din nou|verifică conexiunea',
]);

// 你 is the familiar you; the polite one is 您.
const INFORMAL_CHINESE = /你/u;

// The app speaks to the user in one register per language, the one the Android and iOS catalogs use
// too and the one the system around the app speaks: German says Sie, Dutch je, Spanish tú,
// Romanian dumneavoastră and Chinese 您. The strings taken over from upstream and the ones Warren
// wrote held opposite registers, so a u on one screen sat beside a je on the next and read as two
// apps, until 2026-12-10.
describe.each([
  { locale: 'de', register: 'Sie', otherRegister: INFORMAL_GERMAN },
  { locale: 'nl', register: 'je', otherRegister: FORMAL_DUTCH },
  { locale: 'es', register: 'tú', otherRegister: FORMAL_SPANISH },
  { locale: 'ro', register: 'dumneavoastră', otherRegister: INFORMAL_ROMANIAN },
  { locale: 'zh-CN', register: '您', otherRegister: INFORMAL_CHINESE },
  { locale: 'zh-TW', register: '您', otherRegister: INFORMAL_CHINESE },
])('the $locale catalog', ({ locale, register, otherRegister }) => {
  it(`addresses the user as ${register} in every string`, () => {
    const all = entries(locale);
    const offenders = all
      .filter((entry) => otherRegister.test(entry.msgstr))
      .map((entry) => `${entry.context} | ${entry.msgid} | ${entry.msgstr}`);

    expect(all.length).toBeGreaterThan(500);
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
