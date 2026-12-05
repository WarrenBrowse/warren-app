import { app, NativeImage, nativeImage, Notification as ElectronNotification } from 'electron';
import os from 'os';
import path from 'path';

import { nonProdAssetSegments } from '../shared/constants/product-env';
import {
  TunnelState,
  WarrenAccountBan,
  WarrenAccountStrikeNotice,
} from '../shared/daemon-rpc-types';
import log from '../shared/logging';
import {
  AccountStrikeNotificationProvider,
  ConnectedNotificationProvider,
  ConnectingNotificationProvider,
  DaemonDisconnectedNotificationProvider,
  DisconnectedNotificationProvider,
  ErrorNotificationProvider,
  PortForwardingNotificationProvider,
  ReconnectingNotificationProvider,
  SystemNotification,
  SystemNotificationAction,
  SystemNotificationCategory,
  SystemNotificationProvider,
  SystemNotificationSeverityType,
} from '../shared/notifications';
import { PortChange } from '../shared/port-forwarding-changes';
import { RoutePath } from '../shared/routes';
import { Scheduler } from '../shared/scheduler';

const THROTTLE_DELAY = 500;

// The icon every system notification carries on Linux and Windows. A non-prod
// build serves the badged copy from a sibling directory under the same file
// name, the rule the menubar tree already follows (src/main/tray-icon.ts):
// without it a beta notification puts the production mark on the desktop of a
// tester who runs both installs. This one is badged rather than recoloured
// because it is the app's own mark, not a state indicator.
export const notificationIconRelativePath = path.join(
  'assets/images',
  ...nonProdAssetSegments,
  'icon-notification.png',
);

export interface Notification {
  specification: SystemNotification;
  notification: ElectronNotification;
}

export interface NotificationSender {
  notify(notification: SystemNotification): void;
  closeNotificationsInCategory(category: SystemNotificationCategory): void;
}

export interface NotificationControllerDelegate {
  openApp(): void;
  openLink(url: string): Promise<void>;
  openRoute(url: RoutePath): void;
  /**
   * We have experienced issues where the
   * notification dot wasn't removed and logging the reason for it to be showing we can narrow the
   * causes down.
   *
   * @param reason Used for debug purposes, it is currently all relevant notification messages..
   */
  showNotificationIcon(value: boolean, reason?: string): void;
}

enum NotificationSuppressReason {
  development,
  windowVisible,
  preference,
  alreadyPresented,
}

export default class NotificationController {
  private reconnecting = false;
  private lastTunnelState?: TunnelState['state'];

  // Second, independent input to the tray dot. A notification's dot lasts as
  // long as that notification does; unread forum activity lasts until it is
  // read, possibly on another machine, so it cannot be expressed as a
  // long-lived notification without lying about one or the other.
  private forumActivityUnread = false;

  private presentedNotifications: { [key: string]: boolean } = {};
  private activeNotifications: Set<Notification> = new Set();
  private dismissedNotifications: Set<SystemNotification> = new Set();
  private throttledNotifications: Map<SystemNotification, Scheduler> = new Map();

  private notificationTitle =
    process.platform === 'linux' && process.env.NODE_ENV !== 'test' ? app.name : '';
  private notificationIcon?: NativeImage;

  constructor(private notificationControllerDelegate: NotificationControllerDelegate) {
    let usePngIcon;
    if (process.platform === 'linux') {
      usePngIcon = true;
    } else if (process.platform === 'win32') {
      usePngIcon = parseInt(os.release().split('.')[0], 10) >= 10;
    } else {
      usePngIcon = false;
    }

    if (usePngIcon) {
      const imagePath = path.join(import.meta.dirname, notificationIconRelativePath);
      // `nativeImage` is undefined when running tests
      this.notificationIcon = nativeImage?.createFromPath(imagePath);
    }
  }

  public dispose() {
    this.throttledNotifications.forEach((scheduler) => scheduler.cancel());

    this.activeNotifications.forEach((notification) => notification.notification.close());
    this.activeNotifications.clear();
  }

  public notifyTunnelState(
    tunnelState: TunnelState,
    hasExcludedApps: boolean,
    isWindowVisible: boolean,
    areSystemNotificationsEnabled: boolean,
    splitTunnelingSupported: boolean,
    ban?: { ban: WarrenAccountBan | null; locale: string },
  ): boolean {
    const notificationProviders: SystemNotificationProvider[] = [
      new ConnectingNotificationProvider({ tunnelState, reconnecting: this.reconnecting }),
      new ConnectedNotificationProvider(tunnelState),
      new ReconnectingNotificationProvider(tunnelState),
      new DisconnectedNotificationProvider({ tunnelState }),
      new ErrorNotificationProvider({
        tunnelState,
        hasExcludedApps,
        splitTunnelingSupported,
        ban: ban?.ban,
        locale: ban?.locale,
      }),
    ];

    const notificationProvider = notificationProviders.find((notification) =>
      notification.mayDisplay(),
    );

    this.reconnecting =
      tunnelState.state === 'disconnecting' && tunnelState.details === 'reconnect';

    const suppress = this.shouldSuppressDuplicateTunnelState(tunnelState);
    this.lastTunnelState = tunnelState.state;

    if (notificationProvider) {
      const notification = notificationProvider.getSystemNotification();

      if (notification) {
        if (suppress) {
          return false;
        }
        return this.notify(notification, isWindowVisible, areSystemNotificationsEnabled);
      } else {
        log.error(
          `Notification providers mayDisplay() returned true but getSystemNotification() returned undefined for ${notificationProvider.constructor.name}`,
        );
      }
    } else {
      this.closeNotificationsInCategory(SystemNotificationCategory.tunnelState);
    }

    return false;
  }

  // A forwarded public port opened, moved or closed. Category `portForwarding`
  // carries the replacement: `notifyImpl` closes the previous toast of the same
  // category, so the newest port is the only one on screen.
  public notifyPortForwardingChange(
    change: PortChange,
    isWindowVisible: boolean,
    areSystemNotificationsEnabled: boolean,
  ): boolean {
    return this.notify(
      new PortForwardingNotificationProvider(change).getSystemNotification(),
      isWindowVisible,
      areSystemNotificationsEnabled,
    );
  }

  // A port-forward abuse strike this device had not warned about. The daemon
  // sends each one once, and each raises exactly one notification.
  public notifyAccountStrike(
    notice: WarrenAccountStrikeNotice,
    locale: string,
    isWindowVisible: boolean,
    areSystemNotificationsEnabled: boolean,
  ): boolean {
    return this.notify(
      new AccountStrikeNotificationProvider(notice, locale).getSystemNotification(),
      isWindowVisible,
      areSystemNotificationsEnabled,
    );
  }

  public notifyDaemonDisconnected(windowVisible: boolean, infoNotificationsEnabled: boolean) {
    this.notify(
      new DaemonDisconnectedNotificationProvider().getSystemNotification(),
      windowVisible,
      infoNotificationsEnabled,
    );
  }

  public setForumActivityIndicator(unread: boolean) {
    if (unread === this.forumActivityUnread) {
      return;
    }
    this.forumActivityUnread = unread;
    this.updateNotificationIcon();
  }

  // Closes still relevant notifications but still lets them affect notification dot in tray icon.
  public dismissActiveNotifications() {
    this.activeNotifications.forEach((notification) => {
      notification.notification.close();
    });
    this.updateNotificationIcon();
  }

  public closeNotificationsInCategory(
    category: SystemNotificationCategory,
    severity?: SystemNotificationSeverityType,
  ) {
    this.forgetNotificationsInCategory(category, severity);
    this.updateNotificationIcon();
  }

  public notify(
    systemNotification: SystemNotification,
    windowVisible: boolean,
    infoNotificationsEnabled: boolean,
  ): boolean {
    const notificationSuppressReason = this.evaluateNotification(
      systemNotification,
      windowVisible,
      infoNotificationsEnabled,
    );
    if (notificationSuppressReason !== undefined) {
      if (
        notificationSuppressReason === NotificationSuppressReason.preference ||
        notificationSuppressReason === NotificationSuppressReason.windowVisible
      ) {
        // A held-back notice supersedes its category as a shown one does:
        // the version check repeats on every window focus with a fresh
        // object each time, and the dot listed every copy.
        this.forgetNotificationsInCategory(
          systemNotification.category,
          systemNotification.severity,
        );
        this.dismissedNotifications.add(systemNotification);
        this.updateNotificationIcon();
      }

      return false;
    }

    // Cancel throttled notifications within the same category
    if (systemNotification.category !== undefined) {
      this.throttledNotifications.forEach((scheduler, specification) => {
        if (specification.category === systemNotification.category) {
          scheduler.cancel();
          this.throttledNotifications.delete(specification);
        }
      });
    }

    if (systemNotification.throttle) {
      const scheduler = new Scheduler();
      scheduler.schedule(() => {
        this.throttledNotifications.delete(systemNotification);
        this.notifyImpl(systemNotification);
      }, THROTTLE_DELAY);

      this.throttledNotifications.set(systemNotification, scheduler);
      return true;
    } else {
      this.notifyImpl(systemNotification);
      return true;
    }
  }

  private forgetNotificationsInCategory(
    category: SystemNotificationCategory,
    severity?: SystemNotificationSeverityType,
  ) {
    this.activeNotifications.forEach((notification) => {
      if (notification.specification.category === category) {
        notification.notification.removeAllListeners('close');
        notification.notification.close();
        this.activeNotifications.delete(notification);
      }
    });
    this.dismissedNotifications.forEach((notification) => {
      if (
        notification.category === category &&
        (severity === undefined || severity >= notification.severity)
      ) {
        this.dismissedNotifications.delete(notification);
      }
    });
  }

  // The daemon can emit multiple consecutive events for the same tunnel state (e.g. a second
  // 'connected' event once the exit IP becomes known). Suppress the repeat to avoid duplicate
  // desktop notifications.
  private shouldSuppressDuplicateTunnelState(tunnelState: TunnelState): boolean {
    if (tunnelState.state !== this.lastTunnelState) {
      return false;
    }
    return tunnelState.state === 'connected' || tunnelState.state === 'disconnected';
  }

  private notifyImpl(systemNotification: SystemNotification): Notification {
    // Remove notifications in the same category if specified
    if (systemNotification.category !== undefined) {
      this.closeNotificationsInCategory(systemNotification.category, systemNotification.severity);
    }

    const notification = this.createNotification(systemNotification);
    this.addActiveNotification(notification);
    notification.notification.show();

    // Close notification of low severity automatically
    if (systemNotification.severity === SystemNotificationSeverityType.info) {
      setTimeout(() => notification.notification.close(), 4000);
    }

    return notification;
  }

  private createNotification(systemNotification: SystemNotification): Notification {
    const notification = this.createElectronNotification(systemNotification);

    // Action buttons are only available on macOS.
    if (process.platform === 'darwin') {
      if (systemNotification.action) {
        notification.actions = [{ type: 'button', text: systemNotification.action.link.text }];
        notification.on('action', () => this.performAction(systemNotification.action));
      }
      notification.on('click', () => this.notificationControllerDelegate.openApp());
    } else if (
      !(
        process.platform === 'win32' &&
        systemNotification.severity === SystemNotificationSeverityType.high
      )
    ) {
      if (systemNotification.action) {
        notification.on('click', () => this.performAction(systemNotification.action));
      } else {
        notification.on('click', () => this.notificationControllerDelegate.openApp());
      }
    }

    return { specification: systemNotification, notification };
  }

  private createElectronNotification(systemNotification: SystemNotification): ElectronNotification {
    return new ElectronNotification({
      title: this.notificationTitle,
      body: systemNotification.message,
      silent: true,
      icon: this.notificationIcon,
      timeoutType:
        systemNotification.severity == SystemNotificationSeverityType.high ? 'never' : 'default',
    });
  }

  private performAction(action?: SystemNotificationAction) {
    if (action) {
      if (action.type === 'navigate-external') {
        void this.notificationControllerDelegate.openLink(action.link.to);
      }

      if (action.type === 'navigate-internal') {
        void this.notificationControllerDelegate.openRoute(action.link.to);
        this.notificationControllerDelegate.openApp();
      }
    }
  }

  private addActiveNotification(notification: Notification) {
    notification.notification.on('close', () => {
      this.dismissedNotifications.add(notification.specification);
      this.activeNotifications.delete(notification);
      this.updateNotificationIcon();
    });
    this.activeNotifications.add(notification);
    this.updateNotificationIcon();
  }

  // Read when the tray icon is built, which happens after the first
  // notification or digest may already have raised the dot.
  public get notificationIconState(): { show: boolean; reason?: string } {
    const activeNotifications = [...this.activeNotifications].map(
      (notification) => notification.specification,
    );
    const notifications = [...activeNotifications, ...this.dismissedNotifications].filter(
      (notification) => notification.severity >= SystemNotificationSeverityType.medium,
    );

    const reasons = notifications.map((notification) => `"${notification.message}"`);
    if (this.forumActivityUnread) {
      reasons.push('"unread forum activity"');
    }

    return reasons.length > 0 ? { show: true, reason: reasons.join(',') } : { show: false };
  }

  private updateNotificationIcon() {
    const { show, reason } = this.notificationIconState;
    this.notificationControllerDelegate.showNotificationIcon(show, reason);
  }

  private evaluateNotification(
    notification: SystemNotification,
    isWindowVisible: boolean,
    areSystemNotificationsEnabled: boolean,
  ): NotificationSuppressReason | undefined {
    if (notification.suppressInDevelopment && process.env.NODE_ENV === 'development') {
      return NotificationSuppressReason.development;
    } else if (isWindowVisible) {
      return NotificationSuppressReason.windowVisible;
    } else if (
      !areSystemNotificationsEnabled &&
      notification.severity <= SystemNotificationSeverityType.low
    ) {
      return NotificationSuppressReason.preference;
    } else if (this.suppressDueToAlreadyPresented(notification)) {
      return NotificationSuppressReason.alreadyPresented;
    }

    return undefined;
  }

  private suppressDueToAlreadyPresented(notification: SystemNotification) {
    const presented = this.presentedNotifications;
    if (notification.presentOnce?.value) {
      if (presented[notification.presentOnce.name]) {
        return true;
      } else {
        presented[notification.presentOnce.name] = true;
        return false;
      }
    } else {
      return false;
    }
  }
}
