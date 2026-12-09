import { heldByBetaGrant } from '../../../../../../shared/account-expiry';
import { messages } from '../../../../../../shared/gettext';
import { Text } from '../../../../../lib/components';
import { FlexColumn } from '../../../../../lib/components/flex-column';
import { FormattedAccountExpiry } from '../formatted-account-expiry/FormattedAccountExpiry';

export function PaidUntilField(props: {
  expiry?: string;
  locale: string;
  betaGrantPending: boolean;
}) {
  // Nothing is paid for yet while the beta grant of a new wallet is on its
  // way: a "Paid until" label would make the activation line read as a date.
  const heldByGrant = heldByBetaGrant(props.expiry, props.betaGrantPending);
  return (
    <FlexColumn gap="tiny">
      {heldByGrant ? null : (
        <Text variant="labelTiny" color="whiteAlpha60">
          {messages.pgettext('account-view', 'Paid until')}
        </Text>
      )}
      <FormattedAccountExpiry
        expiry={props.expiry}
        locale={props.locale}
        betaGrantPending={props.betaGrantPending}
      />
    </FlexColumn>
  );
}
