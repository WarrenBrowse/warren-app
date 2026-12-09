import { messages } from '../../../../shared/gettext';

// The reason the forced-update screen gives: the account's own when warren-api
// refused this build for it, the version's otherwise.
export function blockedUpdateMessage(accountUpdateRequired: boolean): string {
  if (accountUpdateRequired) {
    // TRANSLATORS: account_update_required. Shown on the forced-update screen
    // TRANSLATORS: when the server refused this build because the account now
    // TRANSLATORS: signs in with its post-quantum key, which only a newer build
    // TRANSLATORS: can do. The same key names this text on Android and iOS.
    return messages.pgettext(
      'account_update_required',
      'Update required: this account now signs in with its post-quantum key. Update Warren to keep using it.',
    );
  }
  return messages.pgettext(
    'app-upgrade-view',
    'This version of Warren is no longer supported. To keep your connection protected, you must update the app to keep using it.',
  );
}
