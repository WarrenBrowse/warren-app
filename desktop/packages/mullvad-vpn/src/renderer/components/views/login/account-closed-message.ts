import { messages } from '../../../../shared/gettext';

// What the login screen says when the daemon logged the wallet out because
// warren-api answered that its account moved to another recovery phrase.
export function accountClosedMessage(
  status: { accountClosed: boolean } | null | undefined,
): string | undefined {
  if (!status?.accountClosed) {
    return undefined;
  }
  // TRANSLATORS: account_closed. Shown on the login screen after the server
  // TRANSLATORS: answered that this account moved to another recovery phrase:
  // TRANSLATORS: the app disconnected and signed this device out of it. The
  // TRANSLATORS: same key names this text on Android and iOS.
  return messages.pgettext(
    'account_closed',
    'This account moved to another recovery phrase. Sign in with the new phrase to keep using Warren.',
  );
}
