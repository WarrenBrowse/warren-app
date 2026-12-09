import { sprintf } from 'sprintf-js';

import { formatStandingDay } from '../account-standing';
import { strings, urls } from '../constants';
import {
  AuthFailedError,
  ErrorStateCause,
  ErrorStateDetails,
  TunnelParameterError,
  TunnelState,
  WarrenAccountBan,
} from '../daemon-rpc-types';
import { messages } from '../gettext';
import { RoutePath } from '../routes';
import {
  InAppNotification,
  InAppNotificationAction,
  InAppNotificationProvider,
  InAppNotificationSubtitle,
  InAppNotificationTroubleshootButton,
  SystemNotification,
  SystemNotificationCategory,
  SystemNotificationProvider,
  SystemNotificationSeverityType,
} from './notification';

interface ErrorNotificationContext {
  tunnelState: TunnelState;
  hasExcludedApps: boolean;
  splitTunnelingSupported: boolean;
  // The ban the daemon knows of, when it knows when the ban lapses: the
  // revocation message then names that day.
  ban?: WarrenAccountBan | null;
  locale?: string;
  showFullDiskAccessSettings?: () => void;
  disableSplitTunneling?: () => void;
}

/**
 * Whether another device of the account can be what blocks this one (the
 * device limit, or every session token held elsewhere): the banner then opens
 * the account's device list.
 */
function isCausedByAnotherDevice(details: ErrorStateDetails): boolean {
  return (
    details.blockingError === undefined &&
    details.cause === ErrorStateCause.authFailed &&
    (details.authFailedError === AuthFailedError.tooManyConnections ||
      details.authFailedError === AuthFailedError.noSessionToken)
  );
}

/** Whether two exits refused this device's time: the banner then names the clock. */
function isClockSkew(details: ErrorStateDetails): boolean {
  return (
    details.blockingError === undefined &&
    details.cause === ErrorStateCause.authFailed &&
    details.authFailedError === AuthFailedError.clockSkew
  );
}

/** The banner text, followed by the link to the device list when another device may block this one. */
function withDevicesLink(
  details: ErrorStateDetails,
  subtitle: string,
): string | InAppNotificationSubtitle[] {
  if (!isCausedByAnotherDevice(details)) {
    return subtitle;
  }
  return [
    { content: subtitle },
    {
      content:
        // TRANSLATORS: Link in the blocked-state banner that opens the list of the
        // TRANSLATORS: account's devices.
        messages.pgettext('device-management', 'Manage devices'),
      action: { type: 'navigate-internal', link: { to: RoutePath.devices } },
    },
  ];
}

/**
 * Whether the tunnel is blocked for a revocation: of the device, which the
 * daemon reports as `invalidAccount`, or of the account's access (a ban).
 */
function isRevocation(details: ErrorStateDetails): boolean {
  return (
    details.cause === ErrorStateCause.authFailed &&
    (details.authFailedError === AuthFailedError.invalidAccount ||
      details.authFailedError === AuthFailedError.banned ||
      details.authFailedError === AuthFailedError.bannedPortForwarding)
  );
}

export class ErrorNotificationProvider
  implements SystemNotificationProvider, InAppNotificationProvider
{
  public constructor(private context: ErrorNotificationContext) {}

  public mayDisplay = () => this.context.tunnelState.state === 'error';

  public getSystemNotification(): SystemNotification | undefined {
    if (this.context.tunnelState.state === 'error') {
      let message = this.getMessage(this.context.tunnelState.details);
      if (!this.context.tunnelState.details.blockingError && this.context.hasExcludedApps) {
        if (!this.context.splitTunnelingSupported) {
          message = sprintf(
            // TRANSLATORS: Label for the system notification when the app encountered an error
            // TRANSLATORS: and will block network traffic until the error is resolved.
            messages.pgettext(
              'notifications',
              'Failed to start %(splitTunneling)s. To unblock network traffic, disable split tunneling.',
            ),
            { splitTunneling: strings.splitTunneling.toLowerCase() },
          );
        } else {
          message = `${message} ${sprintf(
            messages.pgettext(
              'notifications',
              'The apps excluded with %(splitTunneling)s might not work properly right now.',
            ),
            { splitTunneling: strings.splitTunneling.toLowerCase() },
          )}`;
        }
      }

      return {
        message,
        severity:
          this.context.tunnelState.details.blockingError === undefined
            ? SystemNotificationSeverityType.low
            : SystemNotificationSeverityType.high,
        category: SystemNotificationCategory.tunnelState,
      };
    } else {
      return undefined;
    }
  }

  public getInAppNotification(): InAppNotification | undefined {
    if (this.context.tunnelState.state === 'error') {
      let subtitle = this.getMessage(this.context.tunnelState.details);
      if (!this.context.tunnelState.details.blockingError && this.context.hasExcludedApps) {
        if (!this.context.splitTunnelingSupported) {
          return {
            indicator: 'error',
            title: messages.pgettext('in-app-notifications', 'BLOCKING INTERNET'),
            subtitle: [
              {
                key: 'split-tunneling-failed-subtitle',
                content: sprintf(
                  // TRANSLATORS: Label for the in-app banner when the app encountered an error
                  // TRANSLATORS: and will block network traffic until the error is resolved.
                  messages.pgettext(
                    'notifications',
                    'Failed to start %(splitTunneling)s. To unblock network traffic, disable split tunneling.',
                  ),
                  { splitTunneling: strings.splitTunneling.toLowerCase() },
                ),
              },
            ],
            action: this.getActions(this.context.tunnelState.details) ?? undefined,
          };
        } else {
          subtitle = `${subtitle} ${sprintf(
            messages.pgettext(
              'notifications',
              'The apps excluded with %(splitTunneling)s might not work properly right now.',
            ),
            { splitTunneling: strings.splitTunneling.toLowerCase() },
          )}`;
        }
      }

      return {
        indicator:
          this.context.tunnelState.details.cause === ErrorStateCause.isOffline
            ? 'warning'
            : 'error',
        title: this.context.tunnelState.details.blockingError
          ? messages.pgettext('in-app-notifications', 'NETWORK TRAFFIC MIGHT BE LEAKING')
          : isRevocation(this.context.tunnelState.details)
            ? messages.pgettext('in-app-notifications', 'ACCESS REVOKED')
            : isClockSkew(this.context.tunnelState.details)
              ? messages.pgettext('in-app-notifications', 'DEVICE CLOCK IS OFF')
              : messages.pgettext('in-app-notifications', 'BLOCKING INTERNET'),
        subtitle: withDevicesLink(this.context.tunnelState.details, subtitle),
        action: this.getActions(this.context.tunnelState.details) ?? undefined,
      };
    } else {
      return undefined;
    }
  }

  /** The day the known ban lapses, formatted for the reader, if it does. */
  private banLapseDay(): string | undefined {
    const lapsesAt = this.context.ban?.lapsesAtUnixSecs;
    if (lapsesAt === null || lapsesAt === undefined) {
      return undefined;
    }
    return formatStandingDay(lapsesAt, this.context.locale ?? 'en');
  }

  private getMessage(errorState: ErrorStateDetails): string {
    if (errorState.blockingError) {
      if (errorState.cause === ErrorStateCause.setFirewallPolicyError) {
        switch (process.platform ?? window.env.platform) {
          case 'win32':
            return messages.pgettext(
              'notifications',
              'Unable to block all network traffic. Try temporarily disabling any third-party antivirus or security software, or report the problem on our community forum.',
            );
          case 'linux':
            return messages.pgettext(
              'notifications',
              'Unable to block all network traffic. Try updating your kernel or report the problem on our community forum.',
            );
        }
      }

      return messages.pgettext(
        'notifications',
        'Unable to block all network traffic. Please troubleshoot or report the problem on our community forum.',
      );
    } else {
      switch (errorState.cause) {
        case ErrorStateCause.authFailed:
          switch (errorState.authFailedError) {
            case AuthFailedError.invalidAccount:
              // The daemon blocks with this reason only for a device the
              // server revoked.
              return messages.pgettext(
                'auth-failure',
                'Blocking internet: this device has been revoked. Log in again to connect, or disconnect to unblock the internet.',
              );

            case AuthFailedError.expiredAccount:
              return messages.pgettext('auth-failure', 'Blocking internet: account is out of time');

            case AuthFailedError.tooManyConnections:
              return messages.pgettext(
                'auth-failure',
                'Too many simultaneous connections on this account. Disconnect another device or try connecting again shortly.',
              );

            case AuthFailedError.banned: {
              const until = this.banLapseDay();
              if (until !== undefined) {
                return sprintf(
                  // TRANSLATORS: Available placeholders:
                  // TRANSLATORS: %(date)s - the day the revocation ends, e.g. 24 September 2027
                  // TRANSLATORS: %(url)s - the public help page, open to every wallet
                  messages.pgettext(
                    'auth-failure',
                    'Blocking internet: your access has been revoked until %(date)s for a usage policy violation. If you believe this is a mistake, write to us from the help page at %(url)s',
                  ),
                  { date: until, url: urls.help },
                );
              }
              return sprintf(
                // TRANSLATORS: Available placeholder:
                // TRANSLATORS: %(url)s - the public help page, open to every wallet
                messages.pgettext(
                  'auth-failure',
                  'Blocking internet: your access has been revoked for a usage policy violation. If you believe this is a mistake, write to us from the help page at %(url)s',
                ),
                { url: urls.help },
              );
            }

            case AuthFailedError.bannedPortForwarding: {
              // Points at the appeal procedure rather than at generic support:
              // a strike is contestable, and the page states on what grounds.
              const until = this.banLapseDay();
              if (until !== undefined) {
                return sprintf(
                  // TRANSLATORS: Available placeholders:
                  // TRANSLATORS: %(date)s - the day the revocation ends, e.g. 24 September 2027
                  // TRANSLATORS: %(url)s - the page explaining how to contest it
                  messages.pgettext(
                    'auth-failure',
                    'Blocking internet: your access has been revoked until %(date)s after repeated abuse reports about a forwarded port. You can contest this at %(url)s',
                  ),
                  { date: until, url: urls.reports },
                );
              }
              return sprintf(
                messages.pgettext(
                  'auth-failure',
                  'Blocking internet: your access has been revoked after repeated abuse reports about a forwarded port. You can contest this at %(url)s',
                ),
                { url: urls.reports },
              );
            }

            case AuthFailedError.noSessionToken:
              return messages.pgettext(
                'auth-failure',
                'This device has no session credentials right now. Another device of your account may be holding them.',
              );

            case AuthFailedError.clockSkew:
              // Same copy as the token issuer's clock banner: one fix, one sentence.
              return messages.pgettext(
                'in-app-notifications',
                'This device’s clock is off: set it right to connect.',
              );

            case AuthFailedError.apiUnreachable:
              return messages.pgettext(
                'auth-failure',
                'Warren cannot reach its server to get what it connects with, so your traffic stays blocked. It connects by itself once the server answers. Disconnect to use the internet without the VPN meanwhile.',
              );

            case AuthFailedError.exitBelowSealFloor:
              return messages.pgettext(
                'auth-failure',
                'This server must be updated before you can connect to it: it does not offer quantum-resistant encryption.',
              );

            case AuthFailedError.unknown:
            default:
              return messages.pgettext(
                'auth-failure',
                'Unable to authenticate account. Please report the problem on our community forum.',
              );
          }
        case ErrorStateCause.ipv6Unavailable:
          return messages.pgettext(
            'notifications',
            'Could not configure IPv6. Disable it in the app or enable it on your device.',
          );
        case ErrorStateCause.setFirewallPolicyError:
          switch (process.platform ?? window.env.platform) {
            case 'win32':
              return messages.pgettext(
                'notifications',
                'Unable to apply firewall rules. Try temporarily disabling any third-party antivirus or security software.',
              );
            case 'linux':
              return messages.pgettext(
                'notifications',
                'Unable to apply firewall rules. Try updating your kernel.',
              );
            default:
              return messages.pgettext('notifications', 'Unable to apply firewall rules.');
          }
        case ErrorStateCause.setDnsError:
          return messages.pgettext(
            'notifications',
            'Unable to set system DNS server. Please report the problem on our community forum.',
          );
        case ErrorStateCause.startTunnelError:
          return messages.pgettext(
            'notifications',
            'Unable to start tunnel connection. Please report the problem on our community forum.',
          );
        case ErrorStateCause.createTunnelDeviceError:
          if (errorState.osError === 4319) {
            return messages.pgettext(
              'notifications',
              'Unable to start tunnel connection. This could be because of conflicts with VMware, please troubleshoot.',
            );
          }

          return messages.pgettext(
            'notifications',
            'Unable to start tunnel connection. Please report the problem on our community forum.',
          );
        case ErrorStateCause.tunnelParameterError:
          return this.getTunnelParameterMessage(errorState.parameterError);
        case ErrorStateCause.isOffline:
          return messages.pgettext(
            'notifications',
            'Your device is offline. The tunnel will automatically connect once your device is back online.',
          );
        case ErrorStateCause.warrenTunnelFlapping:
          return messages.pgettext(
            'notifications',
            'Your network looks unstable: the tunnel reconnected too many times in a row. Reconnect once your connection has settled.',
          );
        case ErrorStateCause.needFullDiskPermissions:
          return messages.pgettext('notifications', 'Failed to enable split tunneling.');
        case ErrorStateCause.splitTunnelError:
          switch (process.platform ?? window.env.platform) {
            case 'darwin':
              return messages.pgettext(
                'notifications',
                'Failed to enable split tunneling. Please try reconnecting or disable split tunneling.',
              );
            default:
              return messages.pgettext(
                'notifications',
                'Unable to communicate with Warren kernel driver. Try reconnecting or report the problem on our community forum.',
              );
          }
      }
    }
  }

  private getTunnelParameterMessage(error: TunnelParameterError): string {
    switch (error) {
      /// TODO: once bridge constraints can be set, add a more descriptive error message
      case TunnelParameterError.noMatchingBridgeRelay:
      case TunnelParameterError.noMatchingRelay:
        return messages.pgettext(
          'notifications',
          'No servers match your settings, try changing server or other settings.',
        );
      case TunnelParameterError.customTunnelHostResolutionError:
        return messages.pgettext(
          'notifications',
          'Unable to resolve host of custom tunnel. Try changing your settings.',
        );
      case TunnelParameterError.ipv4Unavailable:
        // TRANSLATORS: Label for notification when IPv4 is not available.
        return messages.pgettext(
          'notifications',
          'IPv4 is not available, please try changing Device IP version setting.',
        );
      case TunnelParameterError.ipv6Unavailable:
        // TRANSLATORS: Label for notification when IPv6 is not available.
        return messages.pgettext(
          'notifications',
          'IPv6 is not available, please try changing Device IP version setting.',
        );
      case TunnelParameterError.warrenPubkeyMismatch:
        return messages.pgettext(
          'notifications',
          'Server identity mismatch detected. The exit node’s public key has changed.',
        );
      case TunnelParameterError.customExitBelowSealFloor:
        return messages.pgettext(
          'notifications',
          'Your custom exit does not offer quantum-resistant encryption. Update its server, then paste the exit string it prints.',
        );
    }
  }

  private getActions(errorState: ErrorStateDetails): InAppNotificationAction | void {
    const platform = process.platform ?? window.env.platform;

    if (errorState.cause === ErrorStateCause.setFirewallPolicyError && platform === 'linux') {
      return {
        type: 'troubleshoot-dialog',
        troubleshoot: {
          details: messages.pgettext('troubleshoot', 'This might be caused by an outdated kernel.'),
          steps: [
            messages.pgettext('troubleshoot', 'Update your kernel.'),
            messages.pgettext('troubleshoot', 'Make sure you have NF tables support.'),
          ],
        },
      };
    } else if (errorState.cause === ErrorStateCause.setDnsError) {
      const troubleshootSteps = [];
      if (platform === 'darwin') {
        troubleshootSteps.push(
          messages.pgettext(
            'troubleshoot',
            'Try to turn Wi-Fi Calling off in the FaceTime app settings and restart the Mac.',
          ),
          messages.pgettext(
            'troubleshoot',
            'Uninstall or disable other DNS, networking and ads/website blocking apps.',
          ),
        );
      } else if (platform === 'win32') {
        troubleshootSteps.push(
          messages.pgettext(
            'troubleshoot',
            'Uninstall or disable other DNS, networking and ads/website blocking apps.',
          ),
        );
      }

      return {
        type: 'troubleshoot-dialog',
        troubleshoot: {
          details: messages.pgettext(
            'troubleshoot',
            'This error can happen when something other than Warren is actively updating the DNS.',
          ),
          steps: troubleshootSteps,
        },
      };
    } else if (errorState.cause === ErrorStateCause.needFullDiskPermissions) {
      let troubleshootButtons: InAppNotificationTroubleshootButton[] | undefined = undefined;
      if (this.context.showFullDiskAccessSettings) {
        troubleshootButtons = [
          {
            label: messages.pgettext('troubleshoot', 'Open system settings'),
            action: () => this.context.showFullDiskAccessSettings?.(),
            variant: 'success',
          },
          {
            label: messages.pgettext('troubleshoot', 'Disable split tunneling'),
            action: () => this.context.disableSplitTunneling?.(),
            variant: 'destructive',
          },
        ];
      }

      return {
        type: 'troubleshoot-dialog',
        troubleshoot: {
          details: messages.pgettext(
            'troubleshoot',
            'Failed to enable split tunneling. This is because the app is missing system permissions. What you can do:',
          ),
          steps: [
            messages.pgettext(
              'troubleshoot',
              'Enable “Full Disk Access” for “Warren VPN” in the macOS system settings.',
            ),
          ],
          buttons: troubleshootButtons,
        },
      };
    } else if (platform === 'win32' && errorState.cause === ErrorStateCause.splitTunnelError) {
      return {
        type: 'troubleshoot-dialog',
        troubleshoot: {
          details: messages.pgettext(
            'troubleshoot',
            'Unable to communicate with the split tunnel driver.',
          ),
          steps: [
            messages.pgettext(
              'troubleshoot',
              'If you have installed another VPN then try to uninstall that.',
            ),
            messages.pgettext('troubleshoot', 'Try restarting your device.'),
          ],
        },
      };
    } else if (
      errorState.cause === ErrorStateCause.createTunnelDeviceError &&
      errorState.osError === 4319
    ) {
      return {
        type: 'troubleshoot-dialog',
        troubleshoot: {
          details: messages.pgettext(
            'troubleshoot',
            'Unable to start tunnel connection because of a failure when creating the tunnel device. This is often caused by conflicts with the VMware Bridge Protocol.',
          ),
          steps: [
            messages.pgettext('troubleshoot', 'Try to reinstall VMware.'),
            messages.pgettext('troubleshoot', 'Try to uninstall VMware.'),
          ],
        },
      };
    }

    // Every message above that asks the user to report the problem must
    // give them a way to do it: the community forum is the support front
    // door, where the report form of the Support view also posts. Only the causes whose
    // copy mentions reporting get the link; informational states (device
    // offline, account out of time, unstable network) stay action-less.
    if (
      errorState.blockingError !== undefined ||
      (errorState.cause === ErrorStateCause.authFailed &&
        errorState.authFailedError === AuthFailedError.unknown) ||
      errorState.cause === ErrorStateCause.startTunnelError ||
      errorState.cause === ErrorStateCause.createTunnelDeviceError ||
      errorState.cause === ErrorStateCause.splitTunnelError
    ) {
      return {
        type: 'navigate-external',
        link: { to: urls.forum },
      };
    }
  }
}
