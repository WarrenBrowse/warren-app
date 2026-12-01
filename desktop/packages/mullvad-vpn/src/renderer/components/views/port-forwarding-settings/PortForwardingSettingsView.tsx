import { sprintf } from 'sprintf-js';

import { urls } from '../../../../shared/constants';
import { messages } from '../../../../shared/gettext';
import {
  DirectP2pApps,
  directP2pAvailable,
  PortForwardingAdvanced,
  PortForwardingNotificationsSetting,
  PortForwardingSetting,
  PortForwardingStanding,
  PortForwardingStatus,
  TorrentClientSetting,
} from '../../../features/port-forwarding/components';
import { usePortForwarding } from '../../../features/port-forwarding/hooks';
import { Text } from '../../../lib/components';
import { FlexColumn } from '../../../lib/components/flex-column';
import { View } from '../../../lib/components/view';
import { useHistory } from '../../../lib/history';
import { AppNavigationHeader } from '../..';
import { ExternalLink } from '../../ExternalLink';
import { BackAction } from '../../keyboard-navigation';
import { NavigationContainer } from '../../NavigationContainer';
import { NavigationScrollbars } from '../../NavigationScrollbars';
import { HeaderTitle } from '../../SettingsHeader';

/**
 * Port-forwarding settings view (Warren differentiator: Mullvad +
 * IVPN dropped port-forwarding in 2023). Created from scratch since
 * upstream Mullvad removed its own equivalent at the same time.
 *
 * Layout mirrors the existing `MultihopSettingsView` pattern:
 * - Header + back action.
 * - Short explanatory paragraph.
 * - `PortForwardingSetting` row (toggle).
 * - `PortForwardingStatus` block (live public port + countdown when
 *   the refresh loop has produced its first mapping).
 */
export function PortForwardingSettingsView() {
  const { pop } = useHistory();
  // Advanced controls (protocol, preferred port) only matter when the
  // feature is enabled - keeps the screen visually quiet when the
  // user just landed and has the toggle off. Mirrors the
  // WarrenMultiHopSettingsView pattern (country pickers only appear
  // when multi-hop is enabled).
  const { settings } = usePortForwarding();

  return (
    <View backgroundColor="darkBlue">
      <BackAction action={pop}>
        <NavigationContainer>
          <AppNavigationHeader
            title={messages.pgettext('port-forwarding-view', 'Port forwarding')}
          />

          <NavigationScrollbars>
            <View.Content>
              <View.Container horizontalMargin="medium" flexDirection="column" gap="medium">
                <HeaderTitle>
                  {messages.pgettext('port-forwarding-view', 'Port forwarding')}
                </HeaderTitle>
                <FlexColumn gap="large">
                  <FlexColumn gap="small">
                    <Text variant="labelTiny" color="whiteAlpha60">
                      {messages.pgettext(
                        'port-forwarding-view',
                        'Opens a public port on the connected exit and forwards it to your device. Useful for peer-to-peer applications, file sharing, or self-hosted services.',
                      )}
                    </Text>
                    {/* An open port is reachable by anyone, so a third-party abuse
                        report can reach us about it. Saying so here, rather than
                        only in the terms, is what makes the warning that follows
                        foreseeable to whoever opens the port. */}
                    <Text variant="labelTiny" color="whiteAlpha60">
                      {sprintf(
                        messages.pgettext(
                          'port-forwarding-view',
                          'A forwarded port is reachable from the internet. If a third party reports abuse coming from it, we close the port and record a warning on your account; three warnings within 90 days revoke access. Details and how to contest: %(url)s',
                        ),
                        { url: urls.reports },
                      )}
                    </Text>
                    <ExternalLink variant="labelTinySemiBold" to={urls.portForwardingGuide}>
                      <ExternalLink.Text>
                        {
                          // TRANSLATORS: Link to the website page explaining how to
                          // TRANSLATORS: use a forwarded port with a torrent client.
                          messages.pgettext(
                            'port-forwarding-view',
                            'How to set up your torrent client',
                          )
                        }
                      </ExternalLink.Text>
                      <ExternalLink.Icon
                        aria-description={messages.pgettext('accessibility', 'Opens externally')}
                        icon="external"
                      />
                    </ExternalLink>
                  </FlexColumn>
                  <PortForwardingStanding />
                  <PortForwardingSetting />
                  {settings.enabled ? <PortForwardingNotificationsSetting /> : null}
                  {settings.enabled ? <PortForwardingAdvanced /> : null}
                  {settings.enabled && directP2pAvailable() ? <DirectP2pApps /> : null}
                  {settings.enabled ? <TorrentClientSetting /> : null}
                  <PortForwardingStatus />
                </FlexColumn>
              </View.Container>
            </View.Content>
          </NavigationScrollbars>
        </NavigationContainer>
      </BackAction>
    </View>
  );
}
