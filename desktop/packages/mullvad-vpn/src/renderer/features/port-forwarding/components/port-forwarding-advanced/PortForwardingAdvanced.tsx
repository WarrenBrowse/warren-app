import React from 'react';
import { sprintf } from 'sprintf-js';
import styled from 'styled-components';

import {
  NatPmpErrorReason,
  NatPmpMapping,
  NatPmpProto,
  NatPmpRule,
} from '../../../../../shared/daemon-rpc-types';
import { messages } from '../../../../../shared/gettext';
import { RoutePath } from '../../../../../shared/routes';
import { useScheduler } from '../../../../../shared/scheduler';
import { SettingsListItem } from '../../../../components/settings-list-item';
import { copyToClipboard } from '../../../../lib/clipboard';
import { Checkbox, Flex, Icon, IconButton, Text } from '../../../../lib/components';
import { FlexColumn } from '../../../../lib/components/flex-column';
import { spacings } from '../../../../lib/foundations';
import { useHistory } from '../../../../lib/history';
import { useBoolean } from '../../../../lib/utility-hooks';
import {
  formatCountdown,
  NATPMP_MAX_RULES,
  useNatPmpPortBlock,
  usePortForwarding,
} from '../../hooks';
import {
  appliedPort,
  clipboardTextForMapping,
  ClockSkew,
  clockSkewOf,
  mappingForRule,
  newRule,
  protocolsOverlap,
  ruleOffersStableSource,
  rulePort,
  withProtocol,
} from '../../mapping';

const StyledRow = styled.div({
  display: 'flex',
  alignItems: 'center',
  justifyContent: 'space-between',
  width: '100%',
  gap: '12px',
});

// Protocol + port hug the left inset; status + remove hug the right inset. Two
// groups under space-between so the row spans the card edge-to-edge instead of
// packing left and leaving a gap on the right.
const StyledRowGroup = styled.div({
  display: 'flex',
  alignItems: 'center',
  gap: '12px',
  minWidth: 0,
});

const StyledInput = styled.input<{ $disabled: boolean; $invalid: boolean }>(
  ({ $disabled, $invalid }) => ({
    background: 'transparent',
    border: 'none',
    borderBottom: `1px solid ${$invalid ? '#e34c45' : 'rgba(255,255,255,0.4)'}`,
    color: $disabled ? 'rgba(255,255,255,0.4)' : 'white',
    fontFamily: 'inherit',
    fontSize: '14px',
    padding: '4px 0',
    textAlign: 'end',
    width: '7ch',
    cursor: $disabled ? 'not-allowed' : 'text',
    '&:focus': {
      outline: 'none',
      borderBottomColor: $invalid ? '#e34c45' : 'white',
    },
  }),
);

const StyledSelect = styled.select<{ $disabled: boolean }>(({ $disabled }) => ({
  background: 'transparent',
  border: 'none',
  borderBottom: '1px solid rgba(255,255,255,0.4)',
  color: $disabled ? 'rgba(255,255,255,0.4)' : 'white',
  fontFamily: 'inherit',
  fontSize: '14px',
  padding: '4px 0',
  cursor: $disabled ? 'not-allowed' : 'pointer',
  '&:focus': {
    outline: 'none',
    borderBottomColor: 'white',
  },
  '& option': {
    color: 'black',
  },
}));

const StyledRemoveButton = styled.button<{ $disabled: boolean }>(({ $disabled }) => ({
  background: 'transparent',
  border: 'none',
  color: $disabled ? 'rgba(255,255,255,0.3)' : 'rgba(255,255,255,0.7)',
  cursor: $disabled ? 'not-allowed' : 'pointer',
  fontSize: '18px',
  lineHeight: 1,
  padding: '0 4px',
  '&:hover': {
    color: $disabled ? 'rgba(255,255,255,0.3)' : 'white',
  },
}));

const StyledAddButton = styled.button<{ $disabled: boolean }>(({ $disabled }) => ({
  background: 'transparent',
  border: 'none',
  color: $disabled ? 'rgba(255,255,255,0.3)' : '#44ad4d',
  cursor: $disabled ? 'not-allowed' : 'pointer',
  fontFamily: 'inherit',
  fontSize: '14px',
  padding: '4px 0',
  textAlign: 'start',
  '&:hover': {
    textDecoration: $disabled ? 'none' : 'underline',
  },
}));

const StyledStatus = styled.div({
  minWidth: '11ch',
  textAlign: 'end',
});

// The granted port and its copy button read as one unit, pinned to the right
// edge of the status column like the plain status label it replaces.
const StyledMappedStatus = styled.div({
  display: 'flex',
  alignItems: 'center',
  justifyContent: 'flex-end',
  gap: '6px',
});

// Wraps the conflict explanation + actions with breathing room so they do
// not sit flush against the rule row above and the next row below.
const StyledConflictBlock = styled.div({
  paddingTop: '6px',
  paddingBottom: '8px',
  paddingInlineStart: '2px',
});

const StyledConflictActions = styled.div({
  display: 'flex',
  flexWrap: 'wrap',
  gap: '16px',
  paddingTop: '4px',
});

const StyledLinkButton = styled.button<{ $disabled: boolean }>(({ $disabled }) => ({
  background: 'transparent',
  border: 'none',
  color: $disabled ? 'rgba(255,255,255,0.3)' : '#44ad4d',
  cursor: $disabled ? 'not-allowed' : 'pointer',
  fontFamily: 'inherit',
  fontSize: '13px',
  padding: 0,
  textAlign: 'start',
  '&:hover': {
    textDecoration: $disabled ? 'none' : 'underline',
  },
}));

// Must match the exit allocator's range (warren-config
// NATPMP_EXTERNAL_PORT_MIN/MAX). A port outside this range can never be
// honoured by the exit, so we reject it client-side.
const MIN_PORT = 49152;
const MAX_PORT = 65535;

/** A RANDOM port in range not already used by another rule of the same
 * protocol - a valid, non-predictable default for a freshly-added row.
 *
 * Random (not lowest-free): if every client defaulted to 49152 they would
 * all request the same port, maximising cross-client conflicts and making
 * the allocation table trivially predictable. The pool (~16k ports) dwarfs
 * the handful of rules, so a random draw almost always hits free on the
 * first try; the lowest-free scan is only a fallback for the pathological
 * all-colliding case. */
function nextFreePort(rules: NatPmpRule[], protocol: NatPmpProto): number {
  const used = new Set(
    rules.filter((r) => protocolsOverlap(r.protocol, protocol)).map((r) => rulePort(r)),
  );
  const span = MAX_PORT - MIN_PORT + 1;
  for (let i = 0; i < 64; i++) {
    const candidate = MIN_PORT + Math.floor(Math.random() * span);
    if (!used.has(candidate)) {
      return candidate;
    }
  }
  for (let p = MIN_PORT; p <= MAX_PORT; p++) {
    if (!used.has(p)) {
      return p;
    }
  }
  return MIN_PORT;
}

/**
 * Multi-port NAT-PMP editor: a list of port-forward rules (protocol +
 * port), each with its live status, plus an "add a port" affordance and
 * the shared rate-limit countdown. Rendered below the toggle in
 * `PortForwardingSettingsView` when port forwarding is enabled.
 *
 * - Each rule's port is used as BOTH the internal and the suggested
 *   external port ("same port on your device"): the public port the user
 *   picks is the port their app must bind locally.
 * - Up to {@link NATPMP_MAX_RULES} rules (the exit quota). "Add a port"
 *   disables at the cap.
 * - Editing/adding applies immediately (live reconfig - no reconnect).
 * - While the exit rate-limits this client (shared budget), every control
 *   disables with a precise mm:ss countdown so the client never trips the
 *   ban itself.
 */
export function PortForwardingAdvanced() {
  const { rules, mappings, addRule, updateRule, removeRule } = usePortForwarding();
  const block = useNatPmpPortBlock();
  const history = useHistory();
  const controlsDisabled = block.blocked;

  const handleAdd = React.useCallback(() => {
    if (rules.length >= NATPMP_MAX_RULES || controlsDisabled) {
      return;
    }
    void addRule(newRule(nextFreePort(rules, NatPmpProto.both)));
  }, [rules, controlsDisabled, addRule]);

  const isDuplicate = React.useCallback(
    (port: number, protocol: NatPmpProto, exceptIndex: number) =>
      rules.some(
        (r, i) =>
          i !== exceptIndex && protocolsOverlap(r.protocol, protocol) && rulePort(r) === port,
      ),
    [rules],
  );

  // Stable, index-keyed handlers so the row JSX passes a function
  // reference rather than a fresh closure (react/jsx-no-bind).
  const handleRuleProtocol = React.useCallback(
    (index: number, protocol: NatPmpProto) => {
      void updateRule(index, withProtocol(rules[index], protocol));
    },
    [rules, updateRule],
  );

  const handleRuleStableSource = React.useCallback(
    (index: number, stableSource: boolean) => {
      void updateRule(index, { ...rules[index], stableSource });
    },
    [rules, updateRule],
  );

  const handleRulePort = React.useCallback(
    (index: number, port: number) => {
      void updateRule(index, { ...rules[index], suggestedExternalPort: port, internalPort: port });
    },
    [rules, updateRule],
  );

  const handleRuleRemove = React.useCallback(
    (index: number) => {
      void removeRule(index);
    },
    [removeRule],
  );

  // Conflict resolution "let the exit pick a free port": keep the local
  // (internal) port the app listens on, but drop the suggested external
  // port to 0 so the exit allocates any free one. Decouples internal from
  // external for this rule; the granted public port shows in the row
  // status. The remap is live (no reconnect).
  const handleResolveAuto = React.useCallback(
    (index: number) => {
      const port = rulePort(rules[index]);
      void updateRule(index, { ...rules[index], suggestedExternalPort: 0, internalPort: port });
    },
    [rules, updateRule],
  );

  // Conflict resolution "choose another exit": the followed port was taken
  // on this exit; send the user to the location picker to switch.
  const handleChangeExit = React.useCallback(() => {
    history.push(RoutePath.selectLocation);
  }, [history]);

  return (
    <FlexColumn gap="small">
      <SettingsListItem anchorId="port-forwarding-advanced">
        <SettingsListItem.Item>
          <FlexColumn gap="medium" style={{ width: '100%', paddingInlineEnd: spacings.medium }}>
            {rules.length === 0 ? (
              <Text variant="bodySmall" color="whiteAlpha60">
                {messages.pgettext(
                  'port-forwarding-view',
                  'No port yet. Add one to open it on the exit.',
                )}
              </Text>
            ) : (
              rules.map((rule, index) => (
                <PortRuleRow
                  key={`${rule.protocol}-${rulePort(rule)}-${index}`}
                  rule={rule}
                  index={index}
                  mapping={mappingForRule(mappings, rule)}
                  disabled={controlsDisabled}
                  isDuplicate={isDuplicate}
                  onChangeProtocol={handleRuleProtocol}
                  onChangePort={handleRulePort}
                  onChangeStableSource={handleRuleStableSource}
                  onRemove={handleRuleRemove}
                  onResolveAuto={handleResolveAuto}
                  onChangeExit={handleChangeExit}
                />
              ))
            )}
          </FlexColumn>
        </SettingsListItem.Item>
      </SettingsListItem>

      <StyledAddButton
        type="button"
        $disabled={controlsDisabled || rules.length >= NATPMP_MAX_RULES}
        disabled={controlsDisabled || rules.length >= NATPMP_MAX_RULES}
        onClick={handleAdd}>
        {rules.length >= NATPMP_MAX_RULES
          ? sprintf(messages.pgettext('port-forwarding-view', 'Maximum of %(max)d ports reached'), {
              max: NATPMP_MAX_RULES,
            })
          : messages.pgettext('port-forwarding-view', '+ Add a port')}
      </StyledAddButton>

      {/* Single SHARED rate-limit warning for the whole view: the budget
          is per-client, so one countdown governs every row. budget-exhausted
          / rate-limited disable the controls with a precise mm:ss countdown
          to when the next change is allowed - the client therefore never
          lets the user trip the exit's rate-limit. last-chance keeps the
          controls enabled but warns that one more change triggers a block.
          Both self-clear from the clock (see useNatPmpPortBlock). */}
      {block.reason === 'budget-exhausted' || block.reason === 'rate-limited' ? (
        <Text variant="labelTiny" color="yellow">
          {sprintf(
            messages.pgettext(
              'port-forwarding-view',
              'Too many port changes. You can change ports again in %(countdown)s.',
            ),
            { countdown: formatCountdown(block.remainingSecs) },
          )}
        </Text>
      ) : block.reason === 'last-chance' ? (
        <Text variant="labelTiny" color="yellow">
          {messages.pgettext(
            'port-forwarding-view',
            'Last port change before a temporary block. Wait a moment before changing it again.',
          )}
        </Text>
      ) : null}

      <Text variant="labelTiny" color="whiteAlpha60">
        {messages.pgettext(
          'port-forwarding-view',
          'Each port you add is opened on the exit and forwarded to the same port on your device. Changes apply immediately, no reconnection needed.',
        )}
      </Text>
    </FlexColumn>
  );
}

interface PortRuleRowProps {
  rule: NatPmpRule;
  index: number;
  mapping: NatPmpMapping | undefined;
  disabled: boolean;
  isDuplicate: (port: number, protocol: NatPmpProto, exceptIndex: number) => boolean;
  onChangeProtocol: (index: number, protocol: NatPmpProto) => void;
  onChangePort: (index: number, port: number) => void;
  onChangeStableSource: (index: number, stableSource: boolean) => void;
  onRemove: (index: number) => void;
  onResolveAuto: (index: number) => void;
  onChangeExit: () => void;
}

function PortRuleRow({
  rule,
  index,
  mapping,
  disabled,
  isDuplicate,
  onChangeProtocol,
  onChangePort,
  onChangeStableSource,
  onRemove,
  onResolveAuto,
  onChangeExit,
}: PortRuleRowProps) {
  // Single source of truth for the input value, so the form can never diverge
  // from the live status on its right (see {@link appliedPort}).
  const committedPort = appliedPort(rule, mapping);
  const [portDraft, setPortDraft] = React.useState<string>(
    committedPort === 0 ? '' : String(committedPort),
  );
  const [error, setError] = React.useState<string | null>(null);

  // Re-sync when the persisted rule changes underneath us (e.g. a fresh
  // settings snapshot), unless the user is mid-edit on the same value.
  React.useEffect(() => {
    const next = committedPort === 0 ? '' : String(committedPort);
    if (Number(portDraft) === committedPort) {
      return;
    }
    setPortDraft(next);
    // eslint-disable-next-line react-compiler/react-compiler
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [committedPort]);

  const commitPort = React.useCallback(() => {
    const parsed = Number(portDraft.trim());
    if (!Number.isInteger(parsed) || parsed < MIN_PORT || parsed > MAX_PORT) {
      setError(messages.pgettext('port-forwarding-view', 'Port must be between 49152 and 65535.'));
      return;
    }
    if (isDuplicate(parsed, rule.protocol, index)) {
      setError(messages.pgettext('port-forwarding-view', 'This port is already in your list.'));
      return;
    }
    setError(null);
    if (parsed !== committedPort) {
      onChangePort(index, parsed);
    }
  }, [portDraft, rule.protocol, index, isDuplicate, committedPort, onChangePort]);

  const handlePortChange = React.useCallback((e: React.ChangeEvent<HTMLInputElement>) => {
    setPortDraft(e.target.value.replace(/[^0-9]/g, '').slice(0, 5));
  }, []);

  const handlePortKeyDown = React.useCallback(
    (e: React.KeyboardEvent<HTMLInputElement>) => {
      if (e.key === 'Enter') {
        commitPort();
        (e.target as HTMLInputElement).blur();
      }
    },
    [commitPort],
  );

  const handleProtocolChange = React.useCallback(
    (e: React.ChangeEvent<HTMLSelectElement>) => {
      const protocol =
        e.target.value === 'tcp'
          ? NatPmpProto.tcp
          : e.target.value === 'both'
            ? NatPmpProto.both
            : NatPmpProto.udp;
      onChangeProtocol(index, protocol);
    },
    [onChangeProtocol, index],
  );

  const handleStableSourceChange = React.useCallback(
    (checked: boolean) => {
      onChangeStableSource(index, checked);
    },
    [onChangeStableSource, index],
  );

  const handleRemoveClick = React.useCallback(() => {
    onRemove(index);
  }, [onRemove, index]);

  const handleResolveAutoClick = React.useCallback(() => {
    onResolveAuto(index);
  }, [onResolveAuto, index]);

  // A followed port can be taken by another client on a new exit: the
  // exit rejects the suggested port (strict honour-or-error). Offer the
  // user a way out instead of leaving the mapping silently dead. Editing
  // the port field above is the third option (pick a specific new port).
  const portConflict =
    mapping?.status.state === 'failed' && mapping.status.errorReason === 'suggested-port-in-use';

  return (
    <FlexColumn gap="tiny">
      <StyledRow>
        <StyledRowGroup>
          <StyledSelect
            $disabled={disabled}
            disabled={disabled}
            value={rule.protocol}
            onChange={handleProtocolChange}
            aria-label={messages.pgettext('port-forwarding-view', 'Protocol')}>
            <option value={NatPmpProto.both}>TCP+UDP</option>
            <option value={NatPmpProto.udp}>UDP</option>
            <option value={NatPmpProto.tcp}>TCP</option>
          </StyledSelect>
          <StyledInput
            $disabled={disabled}
            $invalid={error !== null}
            disabled={disabled}
            type="text"
            inputMode="numeric"
            pattern="[0-9]*"
            value={portDraft}
            onChange={handlePortChange}
            onBlur={commitPort}
            onKeyDown={handlePortKeyDown}
            placeholder={messages.pgettext('port-forwarding-view', 'port')}
            aria-label={messages.pgettext('port-forwarding-view', 'Port')}
          />
        </StyledRowGroup>
        <StyledRowGroup>
          <StyledStatus>
            <RuleStatus mapping={mapping} />
          </StyledStatus>
          <StyledRemoveButton
            type="button"
            $disabled={disabled}
            disabled={disabled}
            onClick={handleRemoveClick}
            aria-label={messages.pgettext('port-forwarding-view', 'Remove port')}
            title={messages.pgettext('port-forwarding-view', 'Remove port')}>
            ✕
          </StyledRemoveButton>
        </StyledRowGroup>
      </StyledRow>
      {error !== null ? (
        <Text variant="labelTiny" color="red">
          {error}
        </Text>
      ) : null}
      {ruleOffersStableSource(rule.protocol) ? (
        <Checkbox
          checked={rule.stableSource === true}
          onCheckedChange={handleStableSourceChange}
          disabled={disabled}>
          <Flex gap="small" alignItems="flex-start">
            <Checkbox.Trigger>
              <Checkbox.Input />
            </Checkbox.Trigger>
            <FlexColumn gap="tiny">
              <Checkbox.Label>
                {
                  // TRANSLATORS: Option of a forwarded UDP port: requests to the
                  // TRANSLATORS: exit leave from this port, so it keeps one public
                  // TRANSLATORS: source port for every destination.
                  messages.pgettext(
                    'port-forwarding-view',
                    'Stable source port, for direct peer-to-peer',
                  )
                }
              </Checkbox.Label>
              <Text variant="labelTiny" color="whiteAlpha60">
                {messages.pgettext(
                  'port-forwarding-view',
                  'Whatever uses this port can be recognized as the same by every destination it talks to.',
                )}
              </Text>
              <Text variant="labelTiny" color="whiteAlpha60">
                {
                  // TRANSLATORS: An application learns its public address when
                  // TRANSLATORS: it starts: one already running keeps the one it
                  // TRANSLATORS: had before the option was turned on.
                  messages.pgettext(
                    'port-forwarding-view',
                    'Start the application that uses this port, or restart it, after turning this on.',
                  )
                }
              </Text>
            </FlexColumn>
          </Flex>
        </Checkbox>
      ) : null}
      {portConflict ? (
        <StyledConflictBlock>
          <FlexColumn gap="tiny">
            <Text variant="labelTiny" color="whiteAlpha60">
              {messages.pgettext(
                'port-forwarding-view',
                'This public port is already in use on this exit. Keep your port by switching exit, let the exit assign a free public port, or type another port above.',
              )}
            </Text>
            <StyledConflictActions>
              <StyledLinkButton
                type="button"
                $disabled={disabled}
                disabled={disabled}
                onClick={handleResolveAutoClick}>
                {messages.pgettext('port-forwarding-view', 'Assign a free port')}
              </StyledLinkButton>
              <StyledLinkButton type="button" $disabled={false} onClick={onChangeExit}>
                {messages.pgettext('port-forwarding-view', 'Choose another exit')}
              </StyledLinkButton>
            </StyledConflictActions>
          </FlexColumn>
        </StyledConflictBlock>
      ) : null}
    </FlexColumn>
  );
}

/** Per-rule live status, shown inline on its row. */
function RuleStatus({ mapping }: { mapping: NatPmpMapping | undefined }) {
  if (!mapping) {
    return (
      <Text variant="labelTiny" color="whiteAlpha60">
        {messages.pgettext('port-forwarding-view', 'pending…')}
      </Text>
    );
  }
  const status = mapping.status;
  switch (status.state) {
    case 'mapped':
      return (
        <StyledMappedStatus>
          <Text variant="labelTiny" color="green">
            {sprintf(messages.pgettext('port-forwarding-view', 'open: %(port)d'), {
              port: status.externalPort,
            })}
          </Text>
          <CopyPortButton mapping={mapping} />
        </StyledMappedStatus>
      );
    case 'rate-limited':
      return (
        <Text variant="labelTiny" color="whiteAlpha60">
          {messages.pgettext('port-forwarding-view', 'applying…')}
        </Text>
      );
    case 'failed':
      return (
        <Text variant="labelTiny" color="red">
          {natPmpShortFailure(mapping)}
        </Text>
      );
    case 'disabled':
      return (
        <Text variant="labelTiny" color="whiteAlpha60">
          {messages.pgettext('port-forwarding-view', 'disabled')}
        </Text>
      );
    case 'requesting':
    default:
      return (
        <Text variant="labelTiny" color="whiteAlpha60">
          {messages.pgettext('port-forwarding-view', 'requesting…')}
        </Text>
      );
  }
}

const COPIED_ICON_DURATION = 2000;

/** Copies the granted public port to the clipboard, and confirms it for two
 * seconds. The clipboard carries the decimal port alone (see
 * {@link clipboardTextForMapping}), because the next thing that happens to it
 * is a paste into a torrent client's incoming-port field. */
function CopyPortButton({ mapping }: { mapping: NatPmpMapping }) {
  const [justCopied, setJustCopied, resetJustCopied] = useBoolean(false);
  const copiedScheduler = useScheduler();
  const text = clipboardTextForMapping(mapping);

  const handleCopyClick = React.useCallback(async () => {
    if (text === undefined) {
      return;
    }
    if (await copyToClipboard(text)) {
      copiedScheduler.schedule(resetJustCopied, COPIED_ICON_DURATION);
      setJustCopied();
    }
  }, [copiedScheduler, resetJustCopied, setJustCopied, text]);

  if (text === undefined) {
    return null;
  }

  return justCopied ? (
    <Icon icon="checkmark" size="tiny" color="green" />
  ) : (
    <IconButton
      size="tiny"
      onClick={handleCopyClick}
      aria-label={
        // TRANSLATORS: Provided to accessibility tools such as screenreaders to
        // TRANSLATORS: describe the button that copies the granted public port.
        messages.pgettext('port-forwarding-view', 'Copy port number')
      }>
      <IconButton.Icon icon="copy" />
    </IconButton>
  );
}

/** What a rule refused for this device's clock tells the user to do. */
function clockSkewAdvice(skew: ClockSkew | undefined): string {
  if (skew === undefined || skew.seconds === undefined) {
    // TRANSLATORS: Status of a rule whose port entitlement the servers
    // TRANSLATORS: refused because this device's clock is wrong.
    return messages.pgettext(
      'port-forwarding-view',
      'the clock of this device is off, turn on automatic time',
    );
  }
  return skew.direction === 'ahead'
    ? sprintf(
        // TRANSLATORS: Status of a rule whose port entitlement the servers
        // TRANSLATORS: refused because this device's clock runs ahead.
        // TRANSLATORS: Available placeholders:
        // TRANSLATORS: %(seconds)d - how many seconds ahead the clock is
        messages.pgettext(
          'port-forwarding-view',
          'the clock of this device is %(seconds)d s ahead, turn on automatic time',
        ),
        { seconds: skew.seconds },
      )
    : sprintf(
        // TRANSLATORS: Status of a rule whose port entitlement the servers
        // TRANSLATORS: refused because this device's clock runs behind.
        // TRANSLATORS: Available placeholders:
        // TRANSLATORS: %(seconds)d - how many seconds behind the clock is
        messages.pgettext(
          'port-forwarding-view',
          'the clock of this device is %(seconds)d s behind, turn on automatic time',
        ),
        { seconds: skew.seconds },
      );
}

/** Short, inline failure label keyed on the structured reason. */
function natPmpShortFailure(mapping: NatPmpMapping): string {
  const reason: NatPmpErrorReason =
    mapping.status.state === 'failed' ? mapping.status.errorReason : 'unknown';
  switch (reason) {
    case 'suggested-port-in-use':
      return messages.pgettext('port-forwarding-view', 'port in use');
    case 'out-of-resources':
      return messages.pgettext('port-forwarding-view', 'no port available');
    case 'not-authorized':
      // TRANSLATORS: Short status of a rule whose entitlement the server
      // TRANSLATORS: refused; the app asks again on its own.
      return messages.pgettext('port-forwarding-view', 'refused, retrying');
    case 'no-entitlement':
      // TRANSLATORS: Short status of a rule for which no port entitlement
      // TRANSLATORS: could be obtained yet; the app asks again on its own.
      return messages.pgettext('port-forwarding-view', 'port entitlement unavailable, retrying');
    case 'clock-skew':
      return clockSkewAdvice(clockSkewOf(mapping));
    case 'unknown':
    default:
      return messages.pgettext('port-forwarding-view', 'failed');
  }
}
