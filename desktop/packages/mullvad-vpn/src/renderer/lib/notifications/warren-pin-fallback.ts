import { TunnelState } from '../../../shared/daemon-rpc-types';
import { messages } from '../../../shared/gettext';
import { InAppNotification, InAppNotificationProvider } from '../../../shared/notifications';

interface WarrenPinFallbackNotificationContext {
  // Set by the daemon while the connection runs outside the location the
  // user chose, because the signed exit roster withdrew every server there
  // (a fleet rollout drains them). Cleared when it is back there, or when
  // the user chooses another location.
  pinFallbackActive: boolean;
  tunnelState: TunnelState;
}

// Stays up for as long as the connection runs elsewhere, unlike the
// self-expiring maintenance banner: the location shown is the one the
// traffic leaves from, and without this the user would read it as their own
// choice having been ignored. Disconnected, nothing runs anywhere, so there
// is nothing to explain.
export class WarrenPinFallbackNotificationProvider implements InAppNotificationProvider {
  public constructor(private context: WarrenPinFallbackNotificationContext) {}

  public mayDisplay = () =>
    this.context.pinFallbackActive &&
    (this.context.tunnelState.state === 'connected' ||
      this.context.tunnelState.state === 'connecting');

  public getInAppNotification(): InAppNotification {
    return {
      indicator: 'warning',
      title: messages.pgettext('in-app-notifications', 'SERVER MAINTENANCE'),
      // TRANSLATORS: Shown while every server of the location the user chose
      // TRANSLATORS: is under maintenance and the app connects through another
      // TRANSLATORS: country, until a server there is back.
      subtitle: messages.pgettext(
        'in-app-notifications',
        'The servers of the location you chose are under maintenance. You are connected through another country until they are back.',
      ),
    };
  }
}
