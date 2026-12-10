import fs from 'fs';
import { po } from 'gettext-parser';
import path from 'path';
import { describe, expect, it } from 'vitest';

import { mnemonicImportError } from '../../src/renderer/components/warren-mnemonic/mnemonic-import-error';

// Forum topic 247: the refusal said an administrator could use Warren too, and
// a user logged into the administrator account to get in, which the daemon
// refuses like any other account. Privilege means root or an elevated token,
// which no GUI session has; the owner gives the wallet up by signing out.
const LOCALES_DIR = path.resolve(import.meta.dirname, '../../locales');
const CONTEXT = 'launch-view';
const ENGLISH =
  'Only the account that set Warren up on this computer can use it. To use it here, sign out of Warren in that account, or ask the person who uses that account to do it.';
const FRENCH =
  "Seul le compte qui a configuré Warren sur cet ordinateur peut l'utiliser. Pour l'utiliser ici, déconnectez-vous de Warren dans ce compte, ou demandez à la personne qui utilise ce compte de le faire.";
const ROMANIAN =
  'Doar contul care a configurat Warren pe acest computer îl poate folosi. Pentru a-l folosi aici, deconectați-vă din Warren în acel cont sau cereți persoanei care folosește acel cont să o facă.';
const LONG_DASHES = [String.fromCharCode(0x2013), String.fromCharCode(0x2014)];
const locales = fs
  .readdirSync(LOCALES_DIR)
  .filter((entry) => fs.statSync(path.join(LOCALES_DIR, entry)).isDirectory());

function translation(file: string): string | undefined {
  const parsed = po.parse(fs.readFileSync(file));
  return parsed.translations[CONTEXT]?.[ENGLISH]?.msgstr[0];
}

describe('the refusal of an account that did not set Warren up', () => {
  it('names the owner account and how it gives Warren up, and no administrator', () => {
    const text = mnemonicImportError({ type: 'refused', refusal: 'ownedByAnotherAccount' });

    expect(text).toBe(ENGLISH);
    expect(text?.toLowerCase()).not.toContain('administrator');
  });

  it('is in the template', () => {
    const parsed = po.parse(fs.readFileSync(path.join(LOCALES_DIR, 'messages.pot')));
    expect(parsed.translations[CONTEXT]?.[ENGLISH]).toBeDefined();
  });

  it('reads in French and Romanian the words the product chose', () => {
    expect(translation(path.join(LOCALES_DIR, 'fr', 'messages.po'))).toBe(FRENCH);
    expect(translation(path.join(LOCALES_DIR, 'ro', 'messages.po'))).toBe(ROMANIAN);
  });

  it.each(locales)('is translated in %s, without a long dash', (locale) => {
    const text = translation(path.join(LOCALES_DIR, locale, 'messages.po')) ?? '';
    expect(text).not.toBe('');
    for (const dash of LONG_DASHES) {
      expect(text.includes(dash)).toBe(false);
    }
  });
});
