import React from 'react';
import styled from 'styled-components';

import { messages } from '../../../shared/gettext';
import { Text } from '../../lib/components';
import { FlexColumn } from '../../lib/components/flex-column';
import { colors, Radius, spacings } from '../../lib/foundations';
import { mnemonicWordTarget } from './mnemonic-length';
import { useMnemonicOnScreen } from './use-mnemonic-on-screen';

// 12 or 24 word BIP39 mnemonic input. Shared between the login view's
// restore step and the settings restore view (`RestoreMnemonicView`).
// The word counter is feedback only: the daemon performs the wordlist
// and checksum validation.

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
`;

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
  'data-testid'?: string;
};

export function MnemonicTextarea({
  value,
  onValueChange,
  placeholder = 'word1 word2 word3 ...',
  rows = 3,
  ...rest
}: MnemonicTextareaProps) {
  const onChange = React.useCallback(
    (e: React.ChangeEvent<HTMLTextAreaElement>) => onValueChange(e.target.value),
    [onValueChange],
  );
  const wordCount = countMnemonicWords(value);
  useMnemonicOnScreen(wordCount > 0);

  return (
    <FlexColumn gap="tiny">
      <StyledTextarea
        rows={rows}
        placeholder={placeholder}
        value={value}
        onChange={onChange}
        // The words of a phrase are Latin whatever the language of the app.
        dir="ltr"
        spellCheck={false}
        autoCapitalize="off"
        autoCorrect="off"
        data-testid={rest['data-testid']}
      />
      <Text variant="labelTiny" color="whiteAlpha60" data-testid="mnemonic-word-count">
        {`${wordCount} / ${mnemonicWordTarget(wordCount)} ${messages.pgettext('keys-view', 'words')}`}
      </Text>
    </FlexColumn>
  );
}
