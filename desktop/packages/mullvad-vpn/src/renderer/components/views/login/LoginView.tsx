import { ReactNode, useCallback, useEffect, useState } from 'react';
import { sprintf } from 'sprintf-js';
import styled from 'styled-components';

import { messages } from '../../../../shared/gettext';
import log from '../../../../shared/logging';
import { useAppContext } from '../../../context';
import { Button, Checkbox, Flex, Spinner, Text } from '../../../lib/components';
import { FlexColumn } from '../../../lib/components/flex-column';
import { Link } from '../../../lib/components/link';
import { View } from '../../../lib/components/view';
import { colors, Radius, spacings } from '../../../lib/foundations';
import { loginStepBack, LoginViewStep, loginViewStep } from '../../../lib/functions/login-step';
import { formatHtml } from '../../../lib/html-formatter';
import { IconBadge } from '../../../lib/icon-badge';
import { useSelector } from '../../../redux/store';
import { AppMainHeader } from '../../app-main-header';
import { ModalAlert, ModalAlertType } from '../../Modal';
import {
  BackupCheckActions,
  backupCheckPasses,
  BackupCheckStep,
  CopyMnemonicButton,
  countMnemonicWords,
  isMnemonicWordCount,
  MnemonicGrid,
  mnemonicImportError,
  MnemonicTextarea,
  normalizeMnemonic,
  PhraseFooter,
  PhraseScrollbars,
  pickBackupCheckPositions,
  usePhraseWordCheck,
} from '../../warren-mnemonic';
import { OnboardingForumHint } from '../onboarding/components';
import { accountClosedMessage } from './account-closed-message';
import {
  StyledBlockMessage,
  StyledBlockMessageContainer,
  StyledBlockTitle,
  StyledStatusIcon,
} from './LoginStyles';

// The logged-out entry screen, redesigned around the Warren wallet
// model: an identity IS a BIP39 recovery phrase, not a public key you
// type in. Two paths:
// - "Create a new account": the daemon mints a fresh identity (and logs
//   in); the GUI then holds on this screen (redux `backup-pending`)
//   showing the new recovery phrase and requires the user to
//   confirm they saved it before proceeding (mandatory backup step).
// - "I already have a recovery phrase": the user pastes a phrase, which
//   the daemon validates + hot-swaps in. Nothing is asked of the server,
//   so a phrase that has no Warren account yet opens one, the same way a
//   freshly created phrase does.

const DangerCallout = styled.div`
  padding: ${spacings.tiny} ${spacings.small};
  border-radius: ${Radius.radius4};
  background-color: ${colors.redAlpha40};
  border: 1px solid ${colors.red40};
`;

type Mode = 'pick' | 'restore';

export function LoginView() {
  const { createNewAccount, finishAccountBackup, getWarrenMnemonic, logout, setWarrenMnemonic } =
    useAppContext();

  const status = useSelector((state) => state.account.status);
  const tunnelState = useSelector((state) => state.connection.status);
  // Set when the daemon logged the wallet out because its account moved to
  // another recovery phrase.
  const accountClosed = accountClosedMessage(useSelector((state) => state.settings.warrenStatus));
  const isPerformingPostUpgrade = useSelector(
    (state) => state.userInterface.isPerformingPostUpgrade,
  );

  const showBlockMessage =
    tunnelState.state === 'error' ||
    (tunnelState.state === 'disconnected' && tunnelState.lockedDown);

  const backupPubkey = status.type === 'backup-pending' ? status.pubkey : null;
  // The daemon is busy minting + logging into the new identity.
  const creating = status.type === 'logging in';
  const createFailed = status.type === 'failed' ? status.error.message : null;

  const [mode, setMode] = useState<Mode>('pick');
  const step = loginViewStep(status.type, mode);
  const backAction = loginStepBack(step);
  const isBackup = step === 'backup';
  const [mnemonic, setMnemonic] = useState<string | null>(null);
  const [confirmed, setConfirmed] = useState(false);
  // The backup step ends with the user typing back a few words of the phrase:
  // `checkPositions` is set while that check is on screen.
  const [checkPositions, setCheckPositions] = useState<number[] | null>(null);
  const [checkAnswers, setCheckAnswers] = useState<string[]>([]);
  const [checkMismatch, setCheckMismatch] = useState(false);
  const [restoreInput, setRestoreInput] = useState('');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [discardConfirmOpen, setDiscardConfirmOpen] = useState(false);

  // Once the daemon has minted the identity (backup-pending), fetch the
  // freshly generated phrase to display for backup.
  useEffect(() => {
    if (isBackup && mnemonic === null) {
      getWarrenMnemonic()
        .then((phrase) => {
          if (phrase) {
            setMnemonic(phrase);
          } else {
            setError(
              messages.pgettext('login-view', 'Could not read the new recovery phrase. Try again.'),
            );
          }
        })
        .catch((e: unknown) => {
          log.error(`getWarrenMnemonic failed: ${(e as Error).message}`);
          setError(
            messages.pgettext('login-view', 'Could not read the new recovery phrase. Try again.'),
          );
        });
    }
  }, [isBackup, mnemonic, getWarrenMnemonic]);

  // Drop the secret from React memory when leaving the view.
  useEffect(() => {
    return () => {
      setMnemonic(null);
      setRestoreInput('');
    };
  }, []);

  const goRestore = useCallback(() => {
    setError(null);
    // Drop any freshly minted phrase still held in state and any stale
    // create-failure before switching to the restore path.
    setMnemonic(null);
    setConfirmed(false);
    setCheckPositions(null);
    setMode('restore');
  }, []);

  const goPick = useCallback(() => {
    setError(null);
    setMode('pick');
  }, []);

  const onCreate = useCallback(() => {
    setError(null);
    setMnemonic(null);
    setConfirmed(false);
    setCheckPositions(null);
    void createNewAccount();
  }, [createNewAccount]);

  const resetBackupCheck = useCallback(() => {
    setCheckPositions(null);
    setCheckAnswers([]);
    setCheckMismatch(false);
  }, []);

  const startBackupCheck = useCallback(() => {
    if (mnemonic === null) {
      return;
    }
    const positions = pickBackupCheckPositions(countMnemonicWords(mnemonic));
    setCheckPositions(positions);
    setCheckAnswers(positions.map(() => ''));
    setCheckMismatch(false);
  }, [mnemonic]);

  const changeCheckAnswer = useCallback((index: number, value: string) => {
    setCheckMismatch(false);
    setCheckAnswers((answers) => answers.map((answer, i) => (i === index ? value : answer)));
  }, []);

  const onConfirmBackup = useCallback(() => {
    if (mnemonic === null || checkPositions === null) {
      return;
    }
    if (!backupCheckPasses(mnemonic, checkPositions, checkAnswers)) {
      setCheckMismatch(true);
      return;
    }
    if (backupPubkey) {
      finishAccountBackup(backupPubkey);
    }
  }, [mnemonic, checkPositions, checkAnswers, finishAccountBackup, backupPubkey]);

  const openDiscardConfirm = useCallback(() => setDiscardConfirmOpen(true), []);
  const closeDiscardConfirm = useCallback(() => setDiscardConfirmOpen(false), []);

  // Leaving the backup step means walking away from the identity the daemon
  // already minted and logged into, so it takes a logout to get back to the
  // choice: the `logged out` device event clears the persisted backup gate and
  // returns the view to the pick step. The source deliberately is not the
  // wipe-identity one, since erasing the on-disk seed is reserved for a
  // sign-out the user confirmed they backed up (see `logout_account` in the
  // daemon's management interface).
  const discardNewAccount = useCallback(async () => {
    setDiscardConfirmOpen(false);
    setMnemonic(null);
    setConfirmed(false);
    resetBackupCheck();
    await logout('gui-discard-new-account');
  }, [logout, resetBackupCheck]);

  const restoreWordCount = countMnemonicWords(restoreInput);
  const restoreValid = isMnemonicWordCount(restoreWordCount);
  const restoreWordCheck = usePhraseWordCheck(restoreInput);

  const onRestore = useCallback(async () => {
    setError(null);
    setBusy(true);
    const failure = mnemonicImportError(await setWarrenMnemonic(normalizeMnemonic(restoreInput)));
    // On success the daemon logs in and emits a device event that
    // navigates away from this screen. `busy` stays true on purpose:
    // releasing it before the device event lands re-enables the
    // submit button for a moment on a screen the user is leaving.
    if (failure !== null) {
      setError(failure);
      setBusy(false);
    }
  }, [restoreInput, setWarrenMnemonic]);

  const checkingBackup = isBackup && checkPositions !== null;
  const title = checkingBackup
    ? // TRANSLATORS: Title of the step where the user types back words of the new recovery phrase.
      messages.pgettext('login-view', 'Check your recovery phrase')
    : formTitle(step, isPerformingPostUpgrade);
  const statusIcon = getStatusIcon(isPerformingPostUpgrade, createFailed !== null);
  // The create-failure error belongs to the welcome (pick) step only. In
  // restore/backup steps it would be stale, leftover text under the wrong
  // title, so it is suppressed there.
  const shownError = error ?? (!isBackup && mode === 'pick' ? createFailed : null);

  // The transition state after login shows no step, so it has no way on either.
  let actions: ReactNode = null;
  if (step !== 'loggedIn' && checkingBackup) {
    actions = (
      <BackupCheckActions
        answers={checkAnswers}
        onContinue={onConfirmBackup}
        onBack={resetBackupCheck}
      />
    );
  } else if (step === 'backup' && mnemonic !== null) {
    actions = (
      <BackupActions
        confirmed={confirmed}
        onContinue={startBackupCheck}
        onBack={backAction === 'discard' ? openDiscardConfirm : undefined}
      />
    );
  } else if (step === 'restore') {
    actions = (
      <RestoreActions
        canSubmit={restoreValid && restoreWordCheck.invalidWord === null && !busy}
        busy={busy}
        onSubmit={onRestore}
        onBack={backAction === 'pick' ? goPick : undefined}
      />
    );
  }

  return (
    <View>
      <AppMainHeader>
        {/* Keep the user on the mandatory backup gate: no settings escape
            while creating or while the new phrase is awaiting backup. */}
        <AppMainHeader.SettingsButton disabled={isPerformingPostUpgrade || creating || isBackup} />
      </AppMainHeader>
      {/* A 24-word phrase under long copy is taller than the window: the step
          scrolls above a footer that holds the button that goes on and the
          way back, so both are in reach in every language without scrolling. */}
      <PhraseScrollbars fillContainer>
        <View.Content>
          <View.Container flexDirection="column" horizontalMargin="medium" justifyContent="center">
            <FlexColumn gap="medium">
              {(showBlockMessage || statusIcon) && (
                <Flex justifyContent="center">
                  {showBlockMessage ? <BlockMessage /> : statusIcon}
                </Flex>
              )}

              <View.Container
                gap="medium"
                horizontalMargin="small"
                justifyContent="center"
                flexDirection="column">
                <FlexColumn gap="small">
                  <Text as="h1" variant={isBackup ? 'titleMedium' : 'titleBig'} aria-live="polite">
                    {title}
                  </Text>

                  {shownError && (
                    <FlexColumn gap="small">
                      <Text variant="bodySmall" color="red">
                        {shownError}
                      </Text>
                      <OnboardingForumHint />
                    </FlexColumn>
                  )}

                  {accountClosed && (step === 'pick' || step === 'restore') && (
                    <Text variant="bodySmall" color="white">
                      {accountClosed}
                    </Text>
                  )}

                  {step === 'loggedIn' ? (
                    // Neutral transition state: the view lingers here for
                    // the navigation transition after login settles, and
                    // rendering any real step in that window flashes the
                    // wrong screen before the destination appears.
                    <Flex justifyContent="center">
                      <Spinner size="big" />
                    </Flex>
                  ) : checkingBackup && checkPositions !== null ? (
                    <BackupCheckStep
                      positions={checkPositions}
                      answers={checkAnswers}
                      onAnswerChange={changeCheckAnswer}
                      mismatch={checkMismatch}
                    />
                  ) : step === 'backup' ? (
                    <BackupStep
                      mnemonic={mnemonic}
                      confirmed={confirmed}
                      onConfirmedChange={setConfirmed}
                    />
                  ) : step === 'restore' ? (
                    <RestoreStep
                      value={restoreInput}
                      onValueChange={setRestoreInput}
                      invalidWord={restoreWordCheck.invalidWord}
                      onFocusChange={restoreWordCheck.onFocusChange}
                    />
                  ) : (
                    <PickStep creating={creating} onCreate={onCreate} onRestore={goRestore} />
                  )}
                </FlexColumn>
              </View.Container>
            </FlexColumn>
          </View.Container>
        </View.Content>
      </PhraseScrollbars>
      {actions && <PhraseFooter $inset="large">{actions}</PhraseFooter>}

      <ModalAlert
        isOpen={discardConfirmOpen}
        type={ModalAlertType.caution}
        title={messages.pgettext('login-view', 'Discard this new account?')}
        message={[
          messages.pgettext(
            'login-view',
            'The account that was just created will be abandoned and its recovery phrase will not be shown again.',
          ),
          messages.pgettext(
            'login-view',
            'Go back only if you meant to restore an account you already have.',
          ),
        ]}
        gridButtons={[
          <Button key="keep" onClick={closeDiscardConfirm}>
            <Button.Text>
              {
                // TRANSLATORS: Button that closes the dialog and stays on the recovery-phrase backup step.
                messages.pgettext('login-view', 'Keep it')
              }
            </Button.Text>
          </Button>,
          <Button
            key="discard"
            variant="destructive"
            onClick={discardNewAccount}
            data-testid="login-backup-discard-confirm">
            <Button.Text>
              {
                // TRANSLATORS: Button that abandons the freshly created account and returns to the first screen.
                messages.pgettext('login-view', 'Discard')
              }
            </Button.Text>
          </Button>,
        ]}
        close={closeDiscardConfirm}
      />
    </View>
  );
}

function formTitle(step: LoginViewStep, isPerformingPostUpgrade?: boolean): string {
  if (isPerformingPostUpgrade) {
    return messages.pgettext('login-view', 'Upgrading...');
  }
  switch (step) {
    case 'loggedIn':
      // Transition state: no text, any title here belongs to a step
      // the user already left.
      return '';
    case 'backup':
      // TRANSLATORS: Title of the step that shows the new recovery phrase.
      return messages.pgettext('login-view', 'Back up your recovery phrase');
    case 'restore':
      // TRANSLATORS: Title of the step where the user enters their recovery phrase.
      return messages.pgettext('login-view', 'Restore your account');
    case 'pick':
      // TRANSLATORS: Title of the logged-out welcome screen.
      return messages.pgettext('login-view', 'Welcome to Warren');
  }
}

function getStatusIcon(isPerformingPostUpgrade: boolean | undefined, failed: boolean) {
  // Account creation shows its spinner on the "Create" button itself
  // (see PickStep), so the prominent top spinner is reserved for the
  // post-upgrade wait to avoid two spinners on screen at once.
  if (isPerformingPostUpgrade) {
    return (
      <StyledStatusIcon>
        <Spinner size="big" />
      </StyledStatusIcon>
    );
  }
  if (failed) {
    return (
      <StyledStatusIcon>
        <IconBadge state="negative" />
      </StyledStatusIcon>
    );
  }
  return null;
}

interface PickStepProps {
  creating: boolean;
  onCreate: () => void;
  onRestore: () => void;
}

function PickStep({ creating, onCreate, onRestore }: PickStepProps) {
  return (
    <FlexColumn gap="medium">
      <Text variant="bodySmall" color="whiteAlpha60">
        {messages.pgettext(
          'login-view',
          'Warren uses a non-custodial wallet: your account is a recovery phrase that only you hold.',
        )}
      </Text>
      <Button variant="success" onClick={onCreate} disabled={creating} data-testid="login-create">
        {creating ? (
          <Spinner />
        ) : (
          // TRANSLATORS: Button that creates a brand-new account.
          <Button.Text>{messages.pgettext('login-view', 'Create a new account')}</Button.Text>
        )}
      </Button>
      <Button variant="primary" onClick={onRestore} disabled={creating} data-testid="login-restore">
        <Button.Text>
          {
            // TRANSLATORS: Button that leads to entering a recovery phrase the user already holds,
            // TRANSLATORS: whether it restores a Warren account or was created somewhere else.
            messages.pgettext('login-view', 'I already have a recovery phrase')
          }
        </Button.Text>
      </Button>
    </FlexColumn>
  );
}

interface BackupStepProps {
  mnemonic: string | null;
  confirmed: boolean;
  onConfirmedChange: (value: boolean) => void;
}

function BackupStep({ mnemonic, confirmed, onConfirmedChange }: BackupStepProps) {
  if (!mnemonic) {
    return (
      <Flex justifyContent="center">
        <Spinner size="big" />
      </Flex>
    );
  }
  return (
    <FlexColumn gap="small">
      <DangerCallout>
        <Text variant="footnoteMini" color="white">
          {messages.pgettext(
            'login-view',
            'Write these words down and keep them safe. They are the only way to restore your account if you lose this device.',
          )}
        </Text>
      </DangerCallout>

      <MnemonicGrid mnemonic={mnemonic} revealed data-testid="login-mnemonic-grid" />
      <CopyMnemonicButton mnemonic={mnemonic} data-testid="login-mnemonic-copy" />

      <Checkbox checked={confirmed} onCheckedChange={onConfirmedChange}>
        <Flex gap="small" alignItems="flex-start">
          <Checkbox.Trigger>
            <Checkbox.Input />
          </Checkbox.Trigger>
          <Checkbox.Label>
            {messages.pgettext(
              'login-view',
              'I have written down my recovery phrase in a safe place.',
            )}
          </Checkbox.Label>
        </Flex>
      </Checkbox>
    </FlexColumn>
  );
}

interface BackupActionsProps {
  confirmed: boolean;
  onContinue: () => void;
  onBack?: () => void;
}

function BackupActions({ confirmed, onContinue, onBack }: BackupActionsProps) {
  return (
    <>
      <Button
        variant="success"
        onClick={onContinue}
        disabled={!confirmed}
        data-testid="login-backup-continue">
        <Button.Text>{messages.gettext('Continue')}</Button.Text>
      </Button>

      {onBack && (
        <Link as="button" onClick={onBack} data-testid="login-backup-back">
          <Link.Text>{messages.gettext('Back')}</Link.Text>
        </Link>
      )}
    </>
  );
}

interface RestoreStepProps {
  value: string;
  onValueChange: (value: string) => void;
  invalidWord: number | null;
  onFocusChange: (focused: boolean) => void;
}

function RestoreStep({ value, onValueChange, invalidWord, onFocusChange }: RestoreStepProps) {
  return (
    <FlexColumn gap="medium">
      <Text variant="bodySmall" color="whiteAlpha60">
        {messages.pgettext(
          'login-view',
          'Enter your recovery phrase, 12 or 24 words separated by spaces.',
        )}{' '}
        {
          // TRANSLATORS: Shown under the field where a recovery phrase is entered. Tells a user
          // TRANSLATORS: who brings a phrase created somewhere else that it works here too.
          messages.pgettext(
            'login-view',
            'A phrase that has no Warren account yet opens a new one.',
          )
        }
      </Text>
      <MnemonicTextarea
        value={value}
        onValueChange={onValueChange}
        placeholder="abandon abandon abandon ... about"
        invalidWord={invalidWord}
        onFocusChange={onFocusChange}
        data-testid="login-restore-input"
      />
    </FlexColumn>
  );
}

interface RestoreActionsProps {
  canSubmit: boolean;
  busy: boolean;
  onSubmit: () => void;
  onBack?: () => void;
}

function RestoreActions({ canSubmit, busy, onSubmit, onBack }: RestoreActionsProps) {
  return (
    <>
      <Button
        variant="success"
        onClick={onSubmit}
        disabled={!canSubmit}
        data-testid="login-restore-submit">
        {busy ? (
          <Spinner />
        ) : (
          // TRANSLATORS: Button that restores the account from the entered recovery phrase.
          <Button.Text>{messages.pgettext('login-view', 'Restore account')}</Button.Text>
        )}
      </Button>
      {onBack && (
        <Link as="button" onClick={onBack} disabled={busy} data-testid="login-restore-back">
          <Link.Text>{messages.gettext('Back')}</Link.Text>
        </Link>
      )}
    </>
  );
}

function BlockMessage() {
  const { setLockdownMode, disconnectTunnel } = useAppContext();
  const tunnelState = useSelector((state) => state.connection.status);
  const lockdownMode = tunnelState.state === 'disconnected' && tunnelState.lockedDown;

  const unlock = useCallback(() => {
    if (lockdownMode) {
      void setLockdownMode(false);
    }

    if (tunnelState.state === 'error') {
      void disconnectTunnel('gui-login-unblock');
    }
  }, [lockdownMode, tunnelState, setLockdownMode, disconnectTunnel]);

  const lockdownModeSettingName = messages.pgettext('vpn-settings-view', 'Lockdown mode');
  const message = formatHtml(
    lockdownMode
      ? sprintf(
          // TRANSLATORS: This is a warning message shown when the app is blocking the users
          // TRANSLATORS: internet connection while logged out.
          // TRANSLATORS: Available placeholder:
          // TRANSLATORS: %(lockdownModeSettingName)s - The translation of "Lockdown mode"
          messages.pgettext(
            'login-view',
            '<b>%(lockdownModeSettingName)s</b> is enabled. Disable it to unblock your connection.',
          ),
          { lockdownModeSettingName },
        )
      : // TRANSLATORS: This is a warning message shown when the app is blocking the users
        // TRANSLATORS: internet connection while logged out.
        messages.pgettext('login-view', 'Our kill switch is currently blocking your connection.'),
  );
  const buttonText = lockdownMode ? messages.gettext('Disable') : messages.gettext('Unblock');

  return (
    <StyledBlockMessageContainer>
      <StyledBlockTitle>{messages.gettext('Blocking internet')}</StyledBlockTitle>
      <StyledBlockMessage>{message}</StyledBlockMessage>
      <Button variant="destructive" onClick={unlock}>
        <Button.Text>{buttonText}</Button.Text>
      </Button>
    </StyledBlockMessageContainer>
  );
}
