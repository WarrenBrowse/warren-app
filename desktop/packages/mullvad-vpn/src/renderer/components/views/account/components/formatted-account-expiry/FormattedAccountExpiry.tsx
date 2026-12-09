import { formatDate, hasExpired, heldByBetaGrant } from '../../../../../../shared/account-expiry';
import { messages } from '../../../../../../shared/gettext';
import { Text } from '../../../../../lib/components';

export function FormattedAccountExpiry(props: {
  expiry?: string;
  locale: string;
  betaGrantPending?: boolean;
}) {
  if (props.expiry) {
    if (heldByBetaGrant(props.expiry, props.betaGrantPending ?? false)) {
      // The 404 read of a new beta wallet whose grant is on its way: the
      // grant is about to replace it, so it is not shown as a lapse.
      return (
        <Text variant="bodySmallSemibold">
          {
            // TRANSLATORS: Shown in place of the paid-until date while the beta access of a
            // TRANSLATORS: wallet just created is being granted.
            messages.pgettext('account-view', 'Activating your beta access')
          }
        </Text>
      );
    } else if (hasExpired(props.expiry)) {
      return (
        <Text variant="bodySmallSemibold" color="red">
          {messages.pgettext('account-view', 'OUT OF TIME')}
        </Text>
      );
    } else {
      return <Text variant="bodySmallSemibold">{formatDate(props.expiry, props.locale)}</Text>;
    }
  } else {
    return (
      <Text variant="bodySmallSemibold">
        {messages.pgettext('account-view', 'Currently unavailable')}
      </Text>
    );
  }
}
