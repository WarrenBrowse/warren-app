import { useSelector } from '../../../../../redux/store';
import { PaidUntilField } from '../paid-until-field/PaidUntilField';

export function AccountExpiryRow() {
  const accountExpiry = useSelector((state) => state.account.expiry);
  const betaGrantPending = useSelector((state) => state.account.betaGrantPending);
  const expiryLocale = useSelector((state) => state.userInterface.locale);
  return (
    <PaidUntilField
      expiry={accountExpiry}
      locale={expiryLocale}
      betaGrantPending={betaGrantPending}
    />
  );
}
