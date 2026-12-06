import fs from 'fs';
import { po } from 'gettext-parser';
import path from 'path';
import { renderToStaticMarkup } from 'react-dom/server';
import { ServerStyleSheet } from 'styled-components';
import { describe, expect, it, vi } from 'vitest';

// The renderer component library reads `window.env.platform` at top level.
vi.hoisted(() => {
  (globalThis as { window?: unknown }).window = {
    env: { platform: 'linux', development: false },
  };
});

import {
  isMnemonicWordCount,
  MnemonicGrid,
  MnemonicTextarea,
  mnemonicWordTarget,
} from '../../src/renderer/components/warren-mnemonic';

const PHRASE_12 = 'legal winner thank year wave sausage worth useful legal winner thank yellow';
const PHRASE_24 =
  'legal winner thank year wave sausage worth useful legal winner thank year wave sausage worth useful legal winner thank year wave sausage worth title';

function render(element: React.ReactElement): string {
  const sheet = new ServerStyleSheet();
  try {
    return renderToStaticMarkup(sheet.collectStyles(element));
  } finally {
    sheet.seal();
  }
}

// A new wallet is drawn on 24 words and a wallet created on 12 keeps them, so
// no screen may be built for one length.
describe('the two lengths of a recovery phrase', () => {
  it('opens at 12 and at 24 words and at no other count', () => {
    expect([0, 11, 12, 13, 15, 18, 21, 23, 24, 25].filter(isMnemonicWordCount)).toEqual([12, 24]);
  });

  it('counts up to 12 until the phrase goes past it, then to 24', () => {
    expect([0, 5, 12].map(mnemonicWordTarget)).toEqual([12, 12, 12]);
    expect([13, 24, 30].map(mnemonicWordTarget)).toEqual([24, 24, 24]);
  });

  it('counts a 24-word phrase against 24 under its field', () => {
    const html = render(<MnemonicTextarea value={PHRASE_24} onValueChange={() => {}} />);

    expect(html).toContain('24 / 24 words');
  });

  it('counts a phrase being typed against 12 until it goes past it', () => {
    const typed = PHRASE_12.split(' ').slice(0, 5).join(' ');
    const html = render(<MnemonicTextarea value={typed} onValueChange={() => {}} />);

    expect(html).toContain('5 / 12 words');
  });

  it('numbers every word of a 24-word phrase in the grid', () => {
    const html = render(<MnemonicGrid mnemonic={PHRASE_24} />);

    expect(html).toContain('>24.<');
    expect(html.match(/>\d+\.</g)).toHaveLength(24);
  });
});

const LOCALES_DIR = path.resolve(import.meta.dirname, '../../locales');
const CATALOGS = [
  'messages.pot',
  ...fs
    .readdirSync(LOCALES_DIR)
    .filter((entry) => fs.statSync(path.join(LOCALES_DIR, entry)).isDirectory())
    .map((locale) => path.join(locale, 'messages.po')),
];

// Twelve in the digits the catalogs write numbers in: Western, Arabic-Indic,
// Persian and Burmese.
const TWELVE = /12|١٢|۱۲|၁၂/;
const TWENTY_FOUR = /24|٢٤|۲۴|၂၄/;
const ABOUT_THE_PHRASE = /recovery phrase|recovery words|mnemonic|these words|backup phrase/i;

describe('the copy about the recovery phrase', () => {
  it.each(CATALOGS)('names no single length in %s', (catalog) => {
    const parsed = po.parse(fs.readFileSync(path.join(LOCALES_DIR, catalog)));
    const offenders: string[] = [];

    for (const entries of Object.values(parsed.translations)) {
      for (const entry of Object.values(entries)) {
        const texts = [entry.msgid, ...entry.msgstr];
        if (!ABOUT_THE_PHRASE.test(entry.msgid) && !TWELVE.test(entry.msgid)) {
          continue;
        }
        // A sentence may state the two lengths a phrase can have, never one.
        if (texts.some((text) => TWELVE.test(text) !== TWENTY_FOUR.test(text))) {
          offenders.push(entry.msgid);
        }
      }
    }

    expect(offenders).toEqual([]);
  });
});
