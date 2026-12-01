import { AnimatePresence } from 'motion/react';
import { useCallback, useState } from 'react';

import { Url, urls } from '../../shared/constants';
import { messages } from '../../shared/gettext';
import log from '../../shared/logging';
import {
  CloseToAccountExpiryNotificationProvider,
  ConnectingNotificationProvider,
  ErrorNotificationProvider,
  InAppNotificationAction,
  InAppNotificationProvider,
  InconsistentVersionNotificationProvider,
  LockdownModeNotificationProvider,
  ReconnectingNotificationProvider,
  RenewalUpcomingInAppNotificationProvider,
  UnsupportedVersionNotificationProvider,
} from '../../shared/notifications';
import { useAppContext } from '../context';
import { useSplitTunnelingSupported } from '../features/split-tunneling/hooks';
import {
  useAppUpgradeDownloadProgressValue,
  useAppUpgradeEventType,
  useHasAppUpgradeError,
} from '../hooks';
import { Button } from '../lib/components';
import { useConnectingStuck } from '../lib/connecting-stuck';
import { useExitEgressDead } from '../lib/exit-egress';
import { TransitionType, useHistory } from '../lib/history';
import { useHostOffline } from '../lib/host-offline';
import {
  AppUpgradeErrorNotificationProvider,
  AppUpgradeProgressNotificationProvider,
  AppUpgradeReadyNotificationProvider,
  NewVersionNotificationProvider,
  WarrenAccessRevokedNotificationProvider,
  WarrenAccountStrikeNotificationProvider,
  WarrenAnnouncementNotificationProvider,
  WarrenClockSkewNotificationProvider,
  WarrenConnectingStuckNotificationProvider,
  WarrenEnvStandDownNotificationProvider,
  WarrenExitEgressNotificationProvider,
  WarrenFailoverNotificationProvider,
  WarrenHostOfflineNotificationProvider,
  WarrenLowerEnvActiveNotificationProvider,
  WarrenMaintenanceNotificationProvider,
  WarrenNoticeNotificationProvider,
  WarrenPinFallbackNotificationProvider,
  WarrenPortMigrationNotificationProvider,
  WarrenRevocationUnconfirmedNotificationProvider,
  WarrenUncleanRestoreNotificationProvider,
} from '../lib/notifications';
import { AppUpgradeAvailableNotificationProvider } from '../lib/notifications/app-upgrade-available';
import { useMounted } from '../lib/utility-hooks';
import { convertEventTypeToStep } from '../redux/app-upgrade/helpers';
import { useAppUpgradeError, useVersionSuggestedUpgrade } from '../redux/hooks';
import { IReduxState, useSelector } from '../redux/store';
import { ModalAlert, ModalAlertType, ModalMessage, ModalMessageList } from './Modal';
import {
  NotificationActions,
  NotificationBanner,
  NotificationButton,
  NotificationCloseAction,
  NotificationContent,
  NotificationExpandableSubtitle,
  NotificationLeadIcon,
  NotificationOpenLinkAction,
  NotificationTitle,
  NotificationTroubleshootDialogAction,
} from './NotificationBanner';
import { NotificationSubtitle } from './NotificationSubtitle';
import { WarrenAnnouncementCard } from './WarrenAnnouncementCard';

interface IProps {
  className?: string;
}

export default function NotificationArea(props: IProps) {
  const { showFullDiskAccessSettings } = useAppContext();

  const account = useSelector((state: IReduxState) => state.account);
  const locale = useSelector((state: IReduxState) => state.userInterface.locale);
  const tunnelState = useSelector((state: IReduxState) => state.connection.status);
  const version = useSelector((state: IReduxState) => state.version);

  const lockdownModeSetting = useSelector((state: IReduxState) => state.settings.lockdownMode);
  const hasExcludedApps = useSelector(
    (state: IReduxState) =>
      state.settings.splitTunneling && state.settings.splitTunnelingApplications.length > 0,
  );

  const { setDisplayedChangelog, setDismissedUpgrade, appUpgrade, appUpgradeInstallerStart } =
    useAppContext();

  const currentVersion = useSelector((state) => state.version.current);
  const displayedForVersion = useSelector(
    (state) => state.settings.guiSettings.changelogDisplayedForVersion,
  );
  const changelog = useSelector((state) => state.userInterface.changelog);

  const close = useCallback(() => {
    setDisplayedChangelog();
  }, [setDisplayedChangelog]);

  const [isModalOpen, setIsModalOpen] = useState(false);
  // Full text of a clamped banner, shown in a scrollable modal. Held here
  // rather than in the provider because the providers are pure data.
  const [expandedText, setExpandedText] = useState<{ title: string; content: string }>();

  // Failover banner state. Local to the renderer process: the
  // daemon counter resets on restart, and so should the
  // "acknowledged" mark (so a fresh boot's first failover always
  // surfaces). The banner stays visible while
  // `warrenStatus.failoverCount > warrenFailoverAcknowledged`.
  const [warrenFailoverAcknowledged, setWarrenFailoverAcknowledged] = useState(0);
  const warrenStatus = useSelector((state: IReduxState) => state.settings.warrenStatus);
  const hostOffline = useHostOffline();
  const connectingStuck = useConnectingStuck();
  const exitEgressDead = useExitEgressDead();
  const { clearEnvYield, dismissAnnouncement, dismissNotice, dismissStrike, openAnnouncementUrl } =
    useAppContext();
  const dismissedStrikes = useSelector(
    (state: IReduxState) => state.settings.guiSettings.dismissedStrikes ?? [],
  );
  const dismissedAnnouncements = useSelector(
    (state: IReduxState) => state.settings.guiSettings.dismissedAnnouncements ?? [],
  );
  const dismissedNotices = useSelector(
    (state: IReduxState) => state.settings.guiSettings.dismissedNotices ?? [],
  );
  const openAnnouncementCta = useCallback(
    (url: Url) => {
      void openAnnouncementUrl(url);
    },
    [openAnnouncementUrl],
  );
  const clearEnvYieldNow = useCallback(() => {
    clearEnvYield().catch((error: Error) => {
      // The daemon refuses the re-enable while the other environment still
      // asserts the machine. The next status push re-renders the banner with
      // the reason, so the user is not left with a silent no-op.
      log.error(`Failed to end the environment stand-down: ${error.message}`);
    });
  }, [clearEnvYield]);
  const acknowledgeWarrenFailover = useCallback(() => {
    setWarrenFailoverAcknowledged(warrenStatus?.failoverCount ?? 0);
  }, [warrenStatus?.failoverCount]);

  const { setSplitTunnelingState } = useAppContext();
  const disableSplitTunneling = useCallback(async () => {
    setIsModalOpen(false);
    await setSplitTunnelingState(false);
  }, [setSplitTunnelingState]);

  const updateDismissedForVersion = useSelector(
    (state) => state.settings.guiSettings.updateDismissedForVersion,
  );
  const hasAppUpgradeError = useHasAppUpgradeError();
  const { error } = useAppUpgradeError();

  const restartAppUpgrade = useCallback(() => {
    appUpgrade();
  }, [appUpgrade]);
  const restartAppUpgradeInstaller = useCallback(() => {
    appUpgradeInstallerStart();
  }, [appUpgradeInstallerStart]);

  const { suggestedUpgrade } = useVersionSuggestedUpgrade();

  const { splitTunnelingSupported } = useSplitTunnelingSupported();

  const appUpgradeDownloadProgressValue = useAppUpgradeDownloadProgressValue();
  const appUpgradeEventType = useAppUpgradeEventType();
  const appUpgradeStep = convertEventTypeToStep(appUpgradeEventType);

  // The single slot shows the first provider whose `mayDisplay()` is true, so
  // this array is the priority ladder. `test/unit/notification-area-order.spec.ts`
  // reads it back and pins its head.
  const notificationProviders: InAppNotificationProvider[] = [
    // First of all, above the operator's own messages: it says why this build
    // will not connect at all, and carries the only way back. The day
    // production opens is exactly when it competes with the launch card, on
    // every beta install that just stood down, and a campaign message shown
    // there leaves the reader with an app that refuses to work and no word on
    // why.
    new WarrenEnvStandDownNotificationProvider({
      envYield: warrenStatus?.envYield ?? null,
      clearEnvYield: clearEnvYieldNow,
    }),
    // Then the launch announcement, above the operator notice itself. A
    // warning or an error notice is not dismissible, so ranking it higher
    // would let a long-lived operator statement bury the card for as long as
    // it stands, and the card carries a code that stops being worth anything
    // once the campaign closes. The card steps aside on its own the moment the
    // user dismisses it, and the notice is then the banner that shows.
    new WarrenAnnouncementNotificationProvider({
      announcements: warrenStatus?.announcements ?? [],
      dismissedIds: dismissedAnnouncements,
      dismiss: dismissAnnouncement,
    }),
    // Then the operator broadcast, above the network-loss banner: when the
    // operator has published a notice, that message is the one thing the
    // user must read. The states it covers are still legible in the
    // connect view's own status, and the daemon clears the notice (empty
    // list) as soon as it is erased or lapses.
    new WarrenNoticeNotificationProvider({
      notices: warrenStatus?.notices ?? [],
      dismissedKeys: dismissedNotices,
      dismiss: dismissNotice,
    }),
    // Then the courtesy banner of the build that holds priority, above every
    // connection-state one: it names the install that is about to stand down,
    // which no connection banner covers. Its stand-down counterpart is at the
    // head of this list, not here.
    new WarrenLowerEnvActiveNotificationProvider({
      foreignEnvironments: warrenStatus?.foreignEnvironments ?? [],
    }),
    // Then: losing the network trumps every other banner, and the flag
    // fires on the daemon's offline edge (debounced only past the
    // synthetic ~1 s blips), before the tunnel state machine reacts (it
    // holds Connected through its migration grace window).
    new WarrenHostOfflineNotificationProvider({
      hostOffline: hostOffline,
    }),
    // The servers refuse this device's clock: with no session token the
    // tunnel cannot come up until the user sets the clock right.
    new WarrenClockSkewNotificationProvider({
      tokenClockSkew: warrenStatus?.tokenClockSkew ?? null,
    }),
    // The API refused this device as disconnected without the account's
    // signature: no credential comes until that changes, and the user must
    // know the recovery phrase was kept.
    new WarrenRevocationUnconfirmedNotificationProvider({
      deviceRevocationUnconfirmed: warrenStatus?.deviceRevocationUnconfirmed ?? false,
    }),
    // Same rank family, distinct cause: the host network is fine but
    // the exit stopped forwarding. Only meaningful
    // while the tunnel still claims Connected.
    new WarrenExitEgressNotificationProvider({
      exitEgressDead,
      tunnelConnected: tunnelState.state === 'connected',
    }),
    // Before the plain Connecting banner so a stalled attempt upgrades
    // the banner to the forum help hint instead of spinning forever.
    new WarrenConnectingStuckNotificationProvider({ connectingStuck }),
    new ConnectingNotificationProvider({ tunnelState }),
    new ReconnectingNotificationProvider(tunnelState),
    new LockdownModeNotificationProvider({
      tunnelState,
      lockdownModeSetting,
      hasExcludedApps,
    }),
    new AppUpgradeErrorNotificationProvider({
      hasAppUpgradeError,
      appUpgradeError: error,
      restartAppUpgrade,
      restartAppUpgradeInstaller,
    }),
    new AppUpgradeReadyNotificationProvider({
      appUpgradeEventType,
      suggestedUpgradeVersion: suggestedUpgrade?.version,
    }),
    new AppUpgradeProgressNotificationProvider({
      appUpgradeStep,
      appUpgradeEventType,
      appUpgradeDownloadProgressValue,
    }),
    new ErrorNotificationProvider({
      tunnelState,
      hasExcludedApps,
      showFullDiskAccessSettings,
      disableSplitTunneling,
      splitTunnelingSupported,
      ban: warrenStatus?.accountStanding?.ban,
      locale,
    }),
    // The disconnected counterpart of the ban the error banner above shows:
    // the daemon refuses every connect while access is revoked, and this says
    // why the connect button does nothing.
    new WarrenAccessRevokedNotificationProvider({
      tunnelState,
      accountStanding: warrenStatus?.accountStanding ?? null,
      locale,
    }),
    // Under the tunnel's own error (a ban shows there, with its lapse date),
    // above the version and account banners: three of these revoke the
    // account, and the reader has to see the first.
    new WarrenAccountStrikeNotificationProvider({
      accountStanding: warrenStatus?.accountStanding ?? null,
      dismissedKeys: dismissedStrikes,
      dismiss: dismissStrike,
      locale,
    }),
    new InconsistentVersionNotificationProvider({ consistent: version.consistent }),
    new UnsupportedVersionNotificationProvider(version),
    new WarrenFailoverNotificationProvider({
      failoverCount: warrenStatus?.failoverCount ?? 0,
      acknowledgedCount: warrenFailoverAcknowledged,
      close: acknowledgeWarrenFailover,
    }),
    // Ahead of the maintenance banner, which says the same move happened but
    // expires after five minutes while the connection may stay elsewhere.
    new WarrenPinFallbackNotificationProvider({
      pinFallbackActive: warrenStatus?.pinFallbackActive ?? false,
      tunnelState,
    }),
    new WarrenMaintenanceNotificationProvider({
      maintenanceMigrationActive: warrenStatus?.maintenanceMigrationActive ?? false,
    }),
    new WarrenPortMigrationNotificationProvider({
      portMigrationCancellationActive: warrenStatus?.portMigrationCancellationActive ?? false,
    }),
    new WarrenUncleanRestoreNotificationProvider({
      restoredAfterUncleanShutdown: warrenStatus?.restoredAfterUncleanShutdown ?? false,
    }),
  ];

  if (account.expiry) {
    notificationProviders.push(
      // Before the expiry alarm: when auto-renewal is armed, "expires
      // soon, buy more" is the wrong message and this banner is the
      // in-window half of the legal pre-charge notice.
      new RenewalUpcomingInAppNotificationProvider({
        accountExpiry: account.expiry,
        renewalActive: account.renewalState !== undefined,
      }),
      new CloseToAccountExpiryNotificationProvider({ accountExpiry: account.expiry, locale }),
    );
  }

  notificationProviders.push(
    new NewVersionNotificationProvider({
      currentVersion,
      displayedForVersion,
      changelog,
      close,
    }),
    new AppUpgradeAvailableNotificationProvider({
      platform: window.env.platform,
      suggestedUpgradeVersion: suggestedUpgrade?.version,
      suggestedIsBeta: version.suggestedIsBeta,
      updateDismissedForVersion,
      close: setDismissedUpgrade,
    }),
  );

  const notificationProvider = notificationProviders.find((notification) =>
    notification.mayDisplay(),
  );

  const notification = notificationProvider?.getInAppNotification();
  if (notificationProvider) {
    if (!notification) {
      log.error(
        `Notification providers mayDisplay() returned true but getInAppNotification() returned undefined for ${notificationProvider.constructor.name}`,
      );
    }
  }

  // We only want to animate notifications after first mount,
  // so as to prevent an animation from animating in when the
  // app has just started.
  const mounted = useMounted();
  const isMounted = mounted();

  const expandable =
    notification?.action?.type === 'expand-text' ? notification.action.expand : undefined;
  const showFullText = useCallback(() => setExpandedText(expandable), [expandable]);
  const hideFullText = useCallback(() => setExpandedText(undefined), []);

  // A launch announcement owns the whole banner: its headline is the title, so
  // the level word the other banners carry would be a second title on top of
  // the operator's own words, and its code and call to action do not fit the
  // one-line title/subtitle/action shape.
  const announcementCard =
    notification?.action?.type === 'announcement-card'
      ? notification.action.announcement
      : undefined;

  return (
    <AnimatePresence>
      {notification && (
        <NotificationBanner
          animateIn={isMounted}
          aria-hidden={!notification}
          className={props.className}
          indicator={notification.indicator}>
          {announcementCard ? (
            <>
              <NotificationLeadIcon kind="announcement" indicator={notification.indicator} />
              <WarrenAnnouncementCard
                title={notification.title}
                announcement={announcementCard}
                onOpenCta={openAnnouncementCta}
              />
            </>
          ) : (
            <>
              <NotificationLeadIcon kind={notification.icon} indicator={notification.indicator} />
              <NotificationContent role="status" aria-live="polite">
                <NotificationTitle data-testid="notificationTitle">
                  {notification.title}
                </NotificationTitle>
                {expandable ? (
                  <NotificationExpandableSubtitle
                    text={expandable.content}
                    expandLabel={
                      // TRANSLATORS: Shown under a banner whose text was too long
                      // TRANSLATORS: to fit; opens the full message.
                      messages.pgettext('in-app-notifications', 'Read the full message')
                    }
                    onExpand={showFullText}
                  />
                ) : (
                  <NotificationSubtitle
                    data-testid="notificationSubTitle"
                    subtitle={notification.subtitle}
                  />
                )}
              </NotificationContent>
              {notification.button && (
                <NotificationBannerButton
                  label={notification.button.label}
                  action={notification.button.action}
                />
              )}
              {notification.action && (
                <NotificationActionWrapper
                  action={notification.action}
                  isModalOpen={isModalOpen}
                  setIsModalOpen={setIsModalOpen}
                />
              )}
            </>
          )}
          <ModalAlert
            isOpen={expandedText !== undefined}
            type={ModalAlertType.info}
            title={expandedText?.title}
            close={hideFullText}
            buttons={[
              <Button key="close" onClick={hideFullText}>
                <Button.Text>{messages.gettext('Close')}</Button.Text>
              </Button>,
            ]}>
            <ModalMessage>{expandedText?.content}</ModalMessage>
          </ModalAlert>
        </NotificationBanner>
      )}
    </AnimatePresence>
  );
}

interface NotificationActionWrapperProps {
  action: InAppNotificationAction;
  isModalOpen: boolean;
  setIsModalOpen: (isOpen: boolean) => void;
}

function NotificationActionWrapper({
  action,
  isModalOpen,
  setIsModalOpen,
}: NotificationActionWrapperProps) {
  const { openUrl } = useAppContext();

  const closeTroubleshootModal = useCallback(() => setIsModalOpen(false), [setIsModalOpen]);

  const handleClick = useCallback(() => {
    if (action) {
      switch (action.type) {
        case 'navigate-external':
          return openUrl(action.link.to);
        case 'troubleshoot-dialog':
          setIsModalOpen(true);
          break;
        case 'close':
          action.close();
          break;
      }
    }

    return Promise.resolve();
  }, [action, setIsModalOpen, openUrl]);

  const dismissBanner = useCallback(() => {
    if (action.type === 'expand-text' || action.type === 'navigate-external') {
      action.dismiss?.();
    }
    return Promise.resolve();
  }, [action]);

  const openForum = useCallback(() => {
    closeTroubleshootModal();
    void openUrl(urls.forum);
  }, [closeTroubleshootModal, openUrl]);

  let actionComponent: React.ReactElement | undefined;
  if (action) {
    switch (action.type) {
      case 'navigate-external':
        actionComponent = action.dismiss ? (
          <>
            <NotificationOpenLinkAction onClick={handleClick} />
            <NotificationCloseAction onClick={dismissBanner} />
          </>
        ) : (
          <NotificationOpenLinkAction onClick={handleClick} />
        );
        break;
      case 'troubleshoot-dialog':
        actionComponent = (
          <>
            <NotificationTroubleshootDialogAction onClick={handleClick} />
          </>
        );
        break;
      case 'close':
        actionComponent = <NotificationCloseAction onClick={handleClick} />;
    }
  }

  if (action.type === 'expand-text') {
    // The expand control lives under the text, so the column holds only the
    // close, and nothing at all when the banner may not be put away.
    return action.dismiss ? (
      <NotificationActions>
        <NotificationCloseAction onClick={dismissBanner} />
      </NotificationActions>
    ) : null;
  }

  if (action.type === 'announcement-card') {
    // The card carries its own controls, so the action column would only add
    // an empty box next to it.
    return null;
  }

  if (action.type !== 'troubleshoot-dialog') {
    return <NotificationActions>{actionComponent}</NotificationActions>;
  }

  const forumButton = action.troubleshoot?.buttons ? (
    <Button key="forum" onClick={openForum}>
      <Button.Text>
        {
          // TRANSLATORS: Button label opening the community forum to report a problem.
          messages.pgettext('in-app-notifications', 'Report on the forum')
        }
      </Button.Text>
    </Button>
  ) : (
    <Button variant="success" key="forum" onClick={openForum}>
      <Button.Text>
        {
          // TRANSLATORS: Button label opening the community forum to report a problem.
          messages.pgettext('in-app-notifications', 'Report on the forum')
        }
      </Button.Text>
    </Button>
  );

  let buttons = [
    forumButton,
    <Button key="back" onClick={closeTroubleshootModal}>
      <Button.Text>{messages.gettext('Back')}</Button.Text>
    </Button>,
  ];

  if (action.troubleshoot?.buttons) {
    const actionButtons = action.troubleshoot.buttons.map(({ variant, label, action }) => (
      <Button key={label} variant={variant} onClick={action}>
        <Button.Text>{label}</Button.Text>
      </Button>
    ));

    buttons = actionButtons.concat(buttons);
  }

  return (
    <>
      <NotificationActions>{actionComponent}</NotificationActions>
      <ModalAlert
        isOpen={isModalOpen}
        type={ModalAlertType.info}
        buttons={buttons}
        close={closeTroubleshootModal}>
        <ModalMessage>{action.troubleshoot?.details}</ModalMessage>
        <ModalMessage>
          <ModalMessageList>
            {action.troubleshoot?.steps.map((step) => <li key={step}>{step}</li>)}
          </ModalMessageList>
        </ModalMessage>
        <ModalMessage>
          {messages.pgettext(
            'troubleshoot',
            'If these steps do not work, please report the problem on our community forum.',
          )}
        </ModalMessage>
      </ModalAlert>
    </>
  );
}

// The banner's labelled button, which follows its link inside the app or out.
function NotificationBannerButton({
  label,
  action,
}: {
  label: string;
  action: InAppNotificationAction;
}) {
  const { openUrl } = useAppContext();
  const history = useHistory();
  const onClick = useCallback(async () => {
    if (action.type === 'navigate-external') {
      await openUrl(action.link.to);
    } else if (action.type === 'navigate-internal') {
      history.push(action.link.to, { transition: TransitionType.show });
    } else if (action.type === 'close') {
      action.close();
    }
  }, [action, history, openUrl]);
  return <NotificationButton label={label} onClick={onClick} />;
}
