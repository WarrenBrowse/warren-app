import React from 'react';
import { sprintf } from 'sprintf-js';
import styled from 'styled-components';

import { messages } from '../../../shared/gettext';
import { Text } from '../../lib/components';
import { FlexColumn } from '../../lib/components/flex-column';
import { colors, Radius, spacings } from '../../lib/foundations';
import { mnemonicWordTarget } from './mnemonic-length';
import { firstInvalidPhraseWord } from './phrase-word';
import { useMnemonicOnScreen } from './use-mnemonic-on-screen';

// 12 or 24 word BIP39 mnemonic input. Shared between the login view's
// restore step and the settings restore view (`RestoreMnemonicView`).
// Each complete word is checked against the BIP-39 wordlists as it is typed;
// the daemon still checks the phrase as a whole, its checksum included.

/**
 * The place of the first complete word of `value` that no wordlist holds, and
 * the focus handlers the field needs to know which word is still being typed.
 * The view holding the phrase keeps its way on disabled while it is not null.
 */
export function usePhraseWordCheck(value: string) {
  const [focused, setFocused] = React.useState(false);
  return { invalidWord: firstInvalidPhraseWord(value, focused), onFocusChange: setFocused };
}

const StyledTextarea = styled.textarea`
  width: 100%;
  /* The field grows with the phrase, so the 24 words of a pasted phrase are
     all in view for a last look before they are sent. Past the cap it
     scrolls, which only a paste that is no phrase reaches. */
  field-sizing: content;
  min-height: 110px;
  max-height: 260px;
  padding: ${spacings.small};
  background-color: ${colors.darkerBlue50};
  border: 1px solid ${colors.whiteAlpha20};
  border-radius: ${Radius.radius4};
  color: ${colors.white};
  font-family: var(--font-family-mono);
  /* The screen around it hyphenates its copy, never the words of a phrase. */
  hyphens: none;
  font-size: 14px;
  line-height: 1.5;
  resize: vertical;

  &::placeholder {
    color: ${colors.whiteAlpha40};
  }

  &:focus-visible {
    outline: 2px solid ${colors.white};
    outline-offset: 2px;
  }

  &[aria-invalid='true'] {
    border-color: ${colors.red};
  }
`;

const PHRASE_WORD_ERROR_ID = 'mnemonic-word-error';

export function countMnemonicWords(input: string): number {
  return input.split(/\s+/).filter((w) => w.length > 0).length;
}

// Canonicalizes a pasted BIP39 phrase before handing it to the daemon:
// trims, lowercases, and collapses runs of whitespace to single spaces.
// Shared by every restore/import entry point so they stay consistent.
export function normalizeMnemonic(input: string): string {
  return input.trim().toLowerCase().split(/\s+/).join(' ');
}

export type MnemonicTextareaProps = {
  value: string;
  onValueChange: (value: string) => void;
  placeholder?: string;
  rows?: number;
  /** The place of the first complete word no wordlist holds, from `usePhraseWordCheck`. */
  invalidWord?: number | null;
  onFocusChange?: (focused: boolean) => void;
  'data-testid'?: string;
};

export function MnemonicTextarea({
  value,
  onValueChange,
  placeholder = 'word1 word2 word3 ...',
  rows = 3,
  invalidWord = null,
  onFocusChange,
  ...rest
}: MnemonicTextareaProps) {
  const onChange = React.useCallback(
    (e: React.ChangeEvent<HTMLTextAreaElement>) => onValueChange(e.target.value),
    [onValueChange],
  );
  const onFocus = React.useCallback(() => onFocusChange?.(true), [onFocusChange]);
  const onBlur = React.useCallback(() => onFocusChange?.(false), [onFocusChange]);
  const wordCount = countMnemonicWords(value);
  useMnemonicOnScreen(wordCount > 0);
  const invalid = invalidWord !== null;

  return (
    <FlexColumn gap="tiny">
      <StyledTextarea
        rows={rows}
        placeholder={placeholder}
        value={value}
        onChange={onChange}
        onFocus={onFocus}
        onBlur={onBlur}
        aria-invalid={invalid}
        aria-describedby={invalid ? PHRASE_WORD_ERROR_ID : undefined}
        // The words of a phrase are Latin whatever the language of the app.
        dir="ltr"
        spellCheck={false}
        autoCapitalize="off"
        autoCorrect="off"
        data-testid={rest['data-testid']}
      />
      {invalid && (
        <Text
          id={PHRASE_WORD_ERROR_ID}
          variant="bodySmall"
          color="red"
          role="alert"
          data-testid="mnemonic-word-error">
          {sprintf(
            // TRANSLATORS: Shown under the recovery phrase field when a word of the phrase is in
            // TRANSLATORS: none of the BIP-39 wordlists. The word itself is never shown.
            // TRANSLATORS: Available placeholders:
            // TRANSLATORS: %(position)d - the place of the word in the phrase, counted from one
            messages.pgettext(
              'warren-mnemonic',
              'Word %(position)d is not a recovery phrase word. Check its spelling.',
            ),
            { position: invalidWord },
          )}
        </Text>
      )}
      <Text variant="labelTiny" color="whiteAlpha60" data-testid="mnemonic-word-count">
        {`${wordCount} / ${mnemonicWordTarget(wordCount)} ${messages.pgettext('keys-view', 'words')}`}
      </Text>
    </FlexColumn>
  );
}
