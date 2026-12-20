import { RoutePath } from '../../../shared/routes';
import { LoginState } from '../../redux/account/reducers';

export function isOnboardingPath(path: string): boolean {
  return path === RoutePath.onboardingWelcome || path.startsWith(`${RoutePath.onboardingWelcome}/`);
}

// A wallet created in this session had its phrase typed back at the backup
// step just before the wizard opened, so the wizard does not show it again. A
// replay from Settings, or a wizard resumed after a restart, still offers it.
export function onboardingStepAfterWelcome(loginState: LoginState): RoutePath {
  return loginState.type === 'ok' && loginState.method === 'new_account'
    ? RoutePath.onboardingSubscription
    : RoutePath.onboardingWallet;
}
