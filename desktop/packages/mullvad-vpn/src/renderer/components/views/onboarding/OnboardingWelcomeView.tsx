import React from 'react';

import { messages } from '../../../../shared/gettext';
import { Button } from '../../../lib/components';
import { onboardingStepAfterWelcome } from '../../../lib/functions/onboarding-route';
import { useHistory } from '../../../lib/history';
import { useSelector } from '../../../redux/store';
import { OnboardingLayout } from './components';

// Welcome banner. Sets the tone "Warren VPN, no compromise
// privacy" and routes the user into the next step.
// A pending onboarding (`onboardingPending`, raised when an identity is
// minted) dispatches the user here from the boot route; users replaying the
// wizard from Settings land here too.
export function OnboardingWelcomeView() {
  const { push } = useHistory();
  const loginState = useSelector((state) => state.account.status);
  const next = React.useCallback(
    () => push(onboardingStepAfterWelcome(loginState)),
    [push, loginState],
  );

  return (
    <OnboardingLayout
      title={messages.pgettext('warren-onboarding', 'Welcome to Warren VPN')}
      description={messages.pgettext(
        'warren-onboarding',
        'A VPN experience without compromise on privacy. No logs. No accounts. No tracking. Just bandwidth.',
      )}
      showBackAction={false}
      actions={
        <Button variant="success" onClick={next} data-testid="onboarding-welcome-next">
          <Button.Text>{messages.pgettext('warren-onboarding', 'Get started')}</Button.Text>
        </Button>
      }
    />
  );
}
