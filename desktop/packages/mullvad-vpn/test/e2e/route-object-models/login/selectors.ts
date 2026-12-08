import { Page } from 'playwright';

export const createSelectors = (page: Page) => ({
  header: () => page.getByRole('heading', { level: 1 }),

  // Welcome (pick) step.
  createAccountButton: () => page.getByTestId('login-create'),
  restoreButton: () => page.getByTestId('login-restore'),

  // Backup step (shown after creating a new account).
  mnemonicGrid: () => page.getByTestId('login-mnemonic-grid'),
  backupConfirmCheckbox: () => page.getByRole('checkbox'),
  backupContinueButton: () => page.getByTestId('login-backup-continue'),
  backupBackButton: () => page.getByTestId('login-backup-back'),
  backupDiscardConfirmButton: () => page.getByTestId('login-backup-discard-confirm'),

  // Backup check (words of the phrase typed back).
  backupCheckWord: (index: number) => page.getByTestId(`login-backup-check-word-${index}`),
  backupCheckContinueButton: () => page.getByTestId('login-backup-check-continue'),
  backupCheckBackButton: () => page.getByTestId('login-backup-check-back'),
  backupCheckMismatch: () => page.getByRole('alert'),

  // Restore step.
  restoreInput: () => page.getByTestId('login-restore-input'),
  restoreSubmitButton: () => page.getByTestId('login-restore-submit'),
  restoreBackButton: () => page.getByTestId('login-restore-back'),
});
