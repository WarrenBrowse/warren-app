import styled, { css } from 'styled-components';

import { colors, Spacings, spacings } from '../../lib/foundations';
import CustomScrollbars from '../CustomScrollbars';
import { NavigationScrollbars } from '../NavigationScrollbars';

// A recovery phrase screen is its content scrolling above a footer that holds the way on, so the
// button stays in reach on the fixed window whatever the length of the phrase and of the copy.
// Long words of a title or a sentence (German compounds) break at the language's hyphenation
// points, which the document's `lang` selects.
const phraseScroll = css`
  flex: 1 1 0;
  min-height: 0;
  hyphens: auto;
`;

export const PhraseScrollbars = styled(CustomScrollbars)`
  ${phraseScroll}
`;

export const PhraseNavigationScrollbars = styled(NavigationScrollbars)`
  ${phraseScroll}
`;

// `$inset` lines the footer up with the content of its screen. The rule on top marks where the
// content scrolls away, so a line cut at that edge reads as more to scroll.
export const PhraseFooter = styled.div<{ $inset: Spacings }>`
  display: flex;
  flex-direction: column;
  flex-shrink: 0;
  gap: ${spacings.medium};
  padding: ${spacings.medium} ${({ $inset }) => spacings[$inset]} ${spacings.large};
  border-top: 1px solid ${colors.whiteAlpha20};
  hyphens: auto;
`;
