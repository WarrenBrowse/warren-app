import { wordlist as czech } from '@scure/bip39/wordlists/czech';
import { wordlist as english } from '@scure/bip39/wordlists/english';
import { wordlist as french } from '@scure/bip39/wordlists/french';
import { wordlist as italian } from '@scure/bip39/wordlists/italian';
import { wordlist as japanese } from '@scure/bip39/wordlists/japanese';
import { wordlist as korean } from '@scure/bip39/wordlists/korean';
import { wordlist as portuguese } from '@scure/bip39/wordlists/portuguese';
import { wordlist as simplifiedChinese } from '@scure/bip39/wordlists/simplified-chinese';
import { wordlist as spanish } from '@scure/bip39/wordlists/spanish';
import { wordlist as traditionalChinese } from '@scure/bip39/wordlists/traditional-chinese';

// The ten BIP-39 wordlists the daemon reads a phrase in, NFKD-normalized as it compares them.
// Built on first use: most sessions never type a phrase.
let phraseWords: ReadonlySet<string> | undefined;

/**
 * Whether `word` belongs to any of the ten BIP-39 wordlists, matched exactly after NFKD, the rule
 * of `vectors/bip39_wordlists_v1.json`. The phrase as a whole still needs one list that holds
 * every word and its checksum, which the daemon checks at submit.
 */
export function isPhraseWord(word: string): boolean {
  const normalized = word.normalize('NFKD');
  if (normalized.length === 0 || /\s/u.test(normalized)) {
    return false;
  }
  phraseWords ??= new Set(
    [
      english,
      simplifiedChinese,
      traditionalChinese,
      czech,
      french,
      italian,
      japanese,
      korean,
      portuguese,
      spanish,
    ].flatMap((list) => list.map((listWord) => listWord.normalize('NFKD'))),
  );
  return phraseWords.has(normalized);
}

/**
 * The place, counted from one, of the first complete word of a phrase field that no wordlist
 * holds, or `null`. A word is complete once whitespace follows it, or once the field has lost
 * focus; the word being typed is never judged. Words are lowercased first, as the import
 * lowercases them. The word itself is never returned, so no screen or log can echo it.
 */
export function firstInvalidPhraseWord(text: string, focused: boolean): number | null {
  const words = text.split(/\s+/u);
  // Whitespace at the end leaves an empty last item: every word before it is complete.
  const lastComplete = !focused || words[words.length - 1] === '';
  let place = 0;
  for (const [index, word] of words.entries()) {
    if (word === '') {
      continue;
    }
    place += 1;
    const complete = index < words.length - 1 || lastComplete;
    if (complete && !isPhraseWord(word.toLowerCase())) {
      return place;
    }
  }
  return null;
}
