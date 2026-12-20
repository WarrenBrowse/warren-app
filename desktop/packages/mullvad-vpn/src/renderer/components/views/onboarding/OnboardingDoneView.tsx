import React from 'react';

import { messages } from '../../../../shared/gettext';
import { RoutePath } from '../../../../shared/routes';
import { useAppContext } from '../../../context';
import useActions from '../../../lib/actionsHook';
import { Button } from '../../../lib/components';
import { useHistory } from '../../../lib/history';
import account from '../../../redux/account/actions';
import { OnboardingLayout } from './components';

// Done. Clears the onboarding gate in the GUI settings so the wizard is not
// re-shown on the next launch (unless the user explicitly chooses "Replay
// onboarding" from Settings). Routes the user to `main` so they can pick a
// country and connect, with `reset` rather than `push` so the wizard does not
// stay under the main view as the navigation-stack root (see OnboardingLayout).
// The account is funded by then (the subscription step only advances on a
// valid expiry): finishing the setup consumes the "time added" state the
// first purchase left, which would otherwise open that screen next.
export function OnboardingDoneView() {
  const { reset } = useHistory();
  const { setOnboardingPending } = useAppContext();
  const { accountSetupFinished } = useActions(account);

  const handleFinish = React.useCallback(() => {
    accountSetupFinished();
    setOnboardingPending(false);
    reset(RoutePath.main);
  }, [accountSetupFinished, setOnboardingPending, reset]);

  return (
    <OnboardingLayout
      title={messages.pgettext('warren-onboarding', 'All set')}
      description={messages.pgettext(
        'warren-onboarding',
        'Configuration complete. Pick a country and connect to Warren.',
      )}
      allowSkip={false}
      actions={
        <Button variant="success" onClick={handleFinish} data-testid="onboarding-done-finish">
          <Button.Text>
            {messages.pgettext('warren-onboarding', 'Pick a country and connect')}
          </Button.Text>
        </Button>
      }
    />
  );
}
