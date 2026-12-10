import fs from 'fs';
import { po } from 'gettext-parser';
import path from 'path';
import { describe, expect, it } from 'vitest';

import { localNamesNote } from '../../src/renderer/features/lan-sharing/utils';

// Forum topic 223: with Local network sharing on, a printer answered on its
// address and not on the name the router gave it. DNS stays in the tunnel by
// design (the firewall drops port 53 outside it before the LAN rules), so the
// setting says so instead of letting the user conclude it is broken.
const LOCALES_DIR = path.resolve(import.meta.dirname, '../../locales');
const REPO_ROOT = path.resolve(import.meta.dirname, '../../../../..');
const CONTEXT = 'vpn-settings-view';
const ENGLISH =
  'Reach these devices by their IP address, such as 192.168.1.20. Names your router gives them, such as livebox, do not resolve while connected, because DNS lookups stay in the tunnel.';
const FRENCH =
  'Joignez ces appareils par leur adresse IP, par exemple 192.168.1.20. Les noms que votre box leur donne, comme livebox, ne fonctionnent pas pendant la connexion, car les requêtes DNS restent dans le tunnel.';
const ROMANIAN =
  'Accesați aceste dispozitive după adresa IP, de exemplu 192.168.1.20. Numele date de router, cum ar fi livebox, nu funcționează cât timp sunteți conectat, deoarece interogările DNS rămân în tunel.';
const LONG_DASHES = [String.fromCharCode(0x2013), String.fromCharCode(0x2014)];
const locales = fs
  .readdirSync(LOCALES_DIR)
  .filter((entry) => fs.statSync(path.join(LOCALES_DIR, entry)).isDirectory());

function catalog(locale: string) {
  return po.parse(fs.readFileSync(path.join(LOCALES_DIR, locale, 'messages.po')));
}

function translation(locale: string): string | undefined {
  return catalog(locale).translations[CONTEXT]?.[ENGLISH]?.msgstr[0];
}

describe('the description of Local network sharing', () => {
  it('says devices are reached by address, and router names do not resolve', () => {
    expect(localNamesNote()).toBe(ENGLISH);
  });

  it('is in the template', () => {
    const parsed = po.parse(fs.readFileSync(path.join(LOCALES_DIR, 'messages.pot')));
    expect(parsed.translations[CONTEXT]?.[ENGLISH]).toBeDefined();
  });

  it('reads in French and Romanian the words the product chose', () => {
    expect(translation('fr')).toBe(FRENCH);
    expect(translation('ro')).toBe(ROMANIAN);
  });

  it.each(locales)('is translated in %s, without a long dash', (locale) => {
    const text = translation(locale) ?? '';
    expect(text).not.toBe('');
    for (const dash of LONG_DASHES) {
      expect(text.includes(dash)).toBe(false);
    }
  });
});

// The other French strings that name the setting already say "Partage du
// réseau local"; the label itself must read the same.
describe('the French name of Local network sharing', () => {
  it('is "Partage du réseau local" on desktop', () => {
    expect(catalog('fr').translations[CONTEXT]?.['Local network sharing']?.msgstr[0]).toBe(
      'Partage du réseau local',
    );
  });

  it('is "Partage du réseau local" on Android', () => {
    const strings = fs.readFileSync(
      path.join(REPO_ROOT, 'android/lib/ui/resource/src/main/res/values-fr/strings.xml'),
      'utf8',
    );
    expect(strings).toContain(
      '<string name="local_network_sharing">Partage du réseau local</string>',
    );
  });
});
