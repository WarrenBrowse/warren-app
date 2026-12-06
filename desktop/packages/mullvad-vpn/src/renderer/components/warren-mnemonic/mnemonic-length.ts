// The two lengths a recovery phrase may have. A new wallet is drawn on the
// longer one, and a phrase of either length opens its wallet, so every screen
// that shows or takes a phrase serves both.
export const MNEMONIC_WORD_COUNTS = [12, 24] as const;

export function isMnemonicWordCount(count: number): boolean {
  return (MNEMONIC_WORD_COUNTS as readonly number[]).includes(count);
}

/**
 * The length the counter under a phrase field counts up to: the shorter one
 * until the phrase goes past it, then the longer. One field serves both
 * phrases without asking which one is being typed.
 */
export function mnemonicWordTarget(count: number): number {
  return MNEMONIC_WORD_COUNTS.find((length) => count <= length) ?? MNEMONIC_WORD_COUNTS[1];
}
