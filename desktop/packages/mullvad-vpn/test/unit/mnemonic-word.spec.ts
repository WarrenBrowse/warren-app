import fs from 'fs';
import path from 'path';
import { describe, expect, it } from 'vitest';

import {
  firstInvalidPhraseWord,
  isPhraseWord,
} from '../../src/renderer/components/warren-mnemonic/phrase-word';

type Vectors = {
  accept: { name: string; mnemonic: string; words: number }[];
  refuse: { name: string; mnemonic: string }[];
};

const vectors = JSON.parse(
  fs.readFileSync(
    path.resolve(import.meta.dirname, '../../../../../vectors/bip39_wordlists_v1.json'),
    'utf8',
  ),
) as Vectors;

// The engine and the TypeScript SDK read a phrase in any of the ten BIP-39 wordlists; the field
// that takes one judges each word by the same lists and the same NFKD match.
describe('a recovery phrase word', () => {
  it('is any word of a phrase the wordlist vectors accept, as typed or after NFKD', () => {
    expect(vectors.accept.length).toBeGreaterThan(0);
    for (const vector of vectors.accept) {
      const typed = vector.mnemonic.trim().split(/\s+/u);
      expect(typed, vector.name).toHaveLength(vector.words);
      for (const word of typed) {
        expect(isPhraseWord(word), vector.name).toBe(true);
        expect(isPhraseWord(word.normalize('NFKD')), vector.name).toBe(true);
      }
    }
  });

  it('is judged alone: each word of a phrase mixing two lists is a phrase word', () => {
    const mixed = vectors.refuse.find(
      (vector) => vector.name === 'english_and_french_words_mixed',
    )!;
    for (const word of mixed.mnemonic.split(/\s+/u)) {
      expect(isPhraseWord(word)).toBe(true);
    }
  });

  it('is not a word typed without its accents, a misspelling, a blank or two words', () => {
    const dropped = vectors.refuse.find((vector) => vector.name === 'french_24_accents_dropped')!;
    expect(dropped.mnemonic.split(/\s+/u)).toContain('mineral');
    expect(isPhraseWord('mineral')).toBe(false);
    expect(isPhraseWord('minéral')).toBe(true);
    expect(isPhraseWord('abandn')).toBe(false);
    expect(isPhraseWord('')).toBe(false);
    expect(isPhraseWord('abandon about')).toBe(false);
  });
});

// A word is complete once whitespace follows it or once the field loses focus. The field names
// the first complete word no list holds by its place, never the word itself.
describe('the first invalid word of a phrase field', () => {
  it('is the first complete word no list holds, counted from one', () => {
    expect(firstInvalidPhraseWord('abandon abandn ability zzz ', true)).toBe(2);
  });

  it('is never the word being typed', () => {
    expect(firstInvalidPhraseWord('abandon abandn', true)).toBeNull();
  });

  it('can be the last word once the field loses focus', () => {
    expect(firstInvalidPhraseWord('abandon abandn', false)).toBe(2);
  });

  it('reads a word whatever its case', () => {
    expect(firstInvalidPhraseWord('Abandon ABOUT', false)).toBeNull();
  });

  it('separates words by any whitespace, the ideographic space included', () => {
    expect(firstInvalidPhraseWord('  abandon\n\tabout　zoo  ', true)).toBeNull();
    expect(firstInvalidPhraseWord('abandon　abandn　', true)).toBe(2);
  });

  it('is nothing in an empty field', () => {
    expect(firstInvalidPhraseWord('', false)).toBeNull();
    expect(firstInvalidPhraseWord('   ', false)).toBeNull();
  });
});
