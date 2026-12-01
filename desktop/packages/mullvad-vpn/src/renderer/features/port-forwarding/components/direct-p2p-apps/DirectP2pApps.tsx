import React from 'react';
import { sprintf } from 'sprintf-js';
import styled from 'styled-components';

import { messages } from '../../../../../shared/gettext';
import { SettingsListItem } from '../../../../components/settings-list-item';
import { useFilePicker } from '../../../../components/views/split-tunneling/hooks/use-file-picker';
import { Text } from '../../../../lib/components';
import { FlexColumn } from '../../../../lib/components/flex-column';
import { spacings } from '../../../../lib/foundations';
import { useNatPmpPortBlock, usePortForwarding } from '../../hooks';
import {
  APP_LEASE_MAX,
  entitlementsExhausted,
  executableName,
  runsOtherPrograms,
} from '../../mapping';
import {
  StyledAddButton,
  StyledRemoveButton,
} from '../port-forwarding-advanced/PortForwardingAdvanced.styles';

const StyledRow = styled.div({
  display: 'flex',
  alignItems: 'center',
  justifyContent: 'space-between',
  width: '100%',
  gap: '12px',
});

const StyledName = styled.div({
  minWidth: 0,
  overflow: 'hidden',
  textOverflow: 'ellipsis',
  whiteSpace: 'nowrap',
});

// Only the Linux daemon reads which process holds a UDP socket today; the
// others drop the list, so the section is not offered there.
export function directP2pAvailable(): boolean {
  return window.env.platform === 'linux';
}

function noop() {}

/**
 * The applications whose UDP sockets get a stable source port on the exit,
 * for direct peer-to-peer, and the mappings they hold right now.
 *
 * Removing an application is how its mappings are revoked: the daemon
 * releases every port of an application that leaves the list.
 */
export function DirectP2pApps() {
  const {
    rules,
    appMappings: live,
    directP2pApps,
    setDirectP2pApps,
    directP2pNeedsNewerKernel,
  } = usePortForwarding();
  const block = useNatPmpPortBlock();

  const addApp = React.useCallback(
    async (path: string) => {
      if (!directP2pApps.includes(path)) {
        await setDirectP2pApps([...directP2pApps, path]);
      }
    },
    [directP2pApps, setDirectP2pApps],
  );

  const removeApp = React.useCallback(
    (path: string) => {
      void setDirectP2pApps(directP2pApps.filter((app) => app !== path));
    },
    [directP2pApps, setDirectP2pApps],
  );

  const pickFile = useFilePicker(messages.pgettext('port-forwarding-view', 'Add'), noop, addApp);

  const handleAdd = React.useCallback(() => {
    void pickFile();
  }, [pickFile]);

  const title = (
    <Text variant="labelTinySemiBold">
      {
        // TRANSLATORS: Title of the list of applications whose UDP ports
        // TRANSLATORS: get a stable source port on the exit.
        messages.pgettext('port-forwarding-view', 'Direct peer-to-peer applications')
      }
    </Text>
  );

  if (directP2pNeedsNewerKernel) {
    return (
      <FlexColumn gap="small">
        {title}
        <Text variant="labelTiny" color="whiteAlpha60">
          {
            // TRANSLATORS: Shown instead of the list of applications when
            // TRANSLATORS: the Linux kernel cannot tell which cgroup a socket
            // TRANSLATORS: was created in.
            messages.pgettext(
              'port-forwarding-view',
              'Direct peer-to-peer for applications needs Linux 5.7 or later.',
            )
          }
        </Text>
      </FlexColumn>
    );
  }

  return (
    <FlexColumn gap="small">
      {title}
      <SettingsListItem>
        <SettingsListItem.Item>
          <FlexColumn gap="medium" style={{ width: '100%', paddingInlineEnd: spacings.medium }}>
            {directP2pApps.length === 0 ? (
              <Text variant="bodySmall" color="whiteAlpha60">
                {messages.pgettext('port-forwarding-view', 'No application yet.')}
              </Text>
            ) : (
              directP2pApps.map((path) => (
                <AppRow key={path} path={path} disabled={block.blocked} onRemove={removeApp} />
              ))
            )}
            {live.map((mapping) =>
              mapping.status.state === 'mapped' ? (
                <Text key={mapping.internalPort} variant="labelTiny" color="green">
                  {sprintf(
                    // TRANSLATORS: A live mapping of a direct peer-to-peer
                    // TRANSLATORS: application.
                    // TRANSLATORS: Available placeholders:
                    // TRANSLATORS: %(port)d - the port the application bound
                    // TRANSLATORS: %(external)d - the public port on the exit
                    messages.pgettext('port-forwarding-view', 'UDP %(port)d open: %(external)d'),
                    { port: mapping.internalPort, external: mapping.status.externalPort },
                  )}
                </Text>
              ) : null,
            )}
          </FlexColumn>
        </SettingsListItem.Item>
      </SettingsListItem>

      <StyledAddButton
        type="button"
        $disabled={block.blocked}
        disabled={block.blocked}
        onClick={handleAdd}>
        {messages.pgettext('port-forwarding-view', '+ Add an application')}
      </StyledAddButton>

      {directP2pApps.length > 0 && entitlementsExhausted(rules.length, live.length) ? (
        <Text variant="labelTiny" color="yellow">
          {messages.pgettext(
            'port-forwarding-view',
            'All 5 port entitlements are in use. Remove a port to let these applications open one.',
          )}
        </Text>
      ) : null}

      <Text variant="labelTiny" color="whiteAlpha60">
        {sprintf(
          // TRANSLATORS: Available placeholders:
          // TRANSLATORS: %(max)d - how many entitlements the applications may hold
          messages.pgettext(
            'port-forwarding-view',
            'The UDP ports these applications bind are opened on the exit with a stable source port, so their peers can reach them directly. They use at most %(max)d of your 5 port entitlements, and only those your ports leave free. Whatever uses such a port can be recognized as the same by every destination it talks to.',
          ),
          { max: APP_LEASE_MAX },
        )}
      </Text>

      <Text variant="labelTiny" color="whiteAlpha60">
        {
          // TRANSLATORS: Sandboxed applications run where the daemon cannot
          // TRANSLATORS: recognize them; a rule on their port works instead.
          messages.pgettext(
            'port-forwarding-view',
            'Flatpak, snap and AppImage applications cannot be listed. Give the port such an application uses a forwarding rule with a stable source port instead.',
          )
        }
      </Text>
    </FlexColumn>
  );
}

interface AppRowProps {
  path: string;
  disabled: boolean;
  onRemove: (path: string) => void;
}

function AppRow({ path, disabled, onRemove }: AppRowProps) {
  const handleRemoveClick = React.useCallback(() => {
    onRemove(path);
  }, [onRemove, path]);

  // TRANSLATORS: Removes an application from the direct peer-to-peer list
  // TRANSLATORS: and closes the ports it holds on the exit.
  const removeLabel = messages.pgettext('port-forwarding-view', 'Remove and close its ports');

  return (
    <FlexColumn gap="tiny">
      <StyledRow>
        <StyledName title={path}>
          <Text variant="bodySmall">{executableName(path)}</Text>
        </StyledName>
        <StyledRemoveButton
          type="button"
          $disabled={disabled}
          disabled={disabled}
          onClick={handleRemoveClick}
          aria-label={removeLabel}
          title={removeLabel}>
          ✕
        </StyledRemoveButton>
      </StyledRow>
      {runsOtherPrograms(path) ? (
        <Text variant="labelTiny" color="yellow">
          {
            // TRANSLATORS: Shown under a listed application that is an
            // TRANSLATORS: interpreter or a runtime (Python, Java, a shell).
            messages.pgettext(
              'port-forwarding-view',
              'This program runs other programs: every script it runs gets the same direct access.',
            )
          }
        </Text>
      ) : null}
    </FlexColumn>
  );
}
