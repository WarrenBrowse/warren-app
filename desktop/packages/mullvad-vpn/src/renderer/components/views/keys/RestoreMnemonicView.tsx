import { useCallback, useEffect, useState } from 'react';
import styled from 'styled-components';

import { messages } from '../../../../shared/gettext';
import { useAppContext } from '../../../context';
import { Button, Checkbox, Text } from '../../../lib/components';
import { Flex } from '../../../lib/components/flex';
import { FlexColumn } from '../../../lib/components/flex-column';
import { View } from '../../../lib/components/view';
import { colors, Radius, spacings } from '../../../lib/foundations';
import { useHistory } from '../../../lib/history';
import { AppNavigationHeader } from '../..';
import { BackAction } from '../../keyboard-navigation';
import { NavigationContainer } from '../../NavigationContainer';
import { HeaderTitle } from '../../SettingsHeader';
import {
  countMnemonicWords,
  isMnemonicWordCount,
  mnemonicImportError,
  MnemonicTextarea,
  normalizeMnemonic,
  PhraseFooter,
  PhraseNavigationScrollbars,
  usePhraseWordCheck,
} from '../../warren-mnemonic';

const DangerCallout = styled.div`
  padding: ${spacings.small} ${spacings.medium};
  border-radius: ${Radius.radius4};
  background-color: ${colors.redAlpha40};
  border: 1px solid ${colors.red40};
`;

export function RestoreMnemonicView() {
  const history = useHistory();
  const { setWarrenMnemonic } = useAppContext();

  const [input, setInput] = useState('');
  const [confirmed, setConfirmed] = useState(false);
  const [submitting, setSubmitting] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [success, setSuccess] = useState(false);

  // Drop the pasted recovery phrase from React memory when leaving the
  // view (it is a secret; do not let it linger after navigation).
  useEffect(() => {
    return () => setInput('');
  }, []);

  const wordCount = countMnemonicWords(input);
  const wordCountValid = isMnemonicWordCount(wordCount);
  const wordCheck = usePhraseWordCheck(input);
  const canSubmit =
    wordCountValid && wordCheck.invalidWord === null && confirmed && !submitting && !success;

  const onSubmit = useCallback(async () => {
    setError(null);
    setSubmitting(true);
    const failure = mnemonicImportError(await setWarrenMnemonic(normalizeMnemonic(input)));
    setSubmitting(false);
    if (failure === null) {
      setSuccess(true);
    } else {
      setError(failure);
    }
  }, [input, setWarrenMnemonic]);

  const onDone = useCallback(() => history.pop(), [history]);

  return (
    <View backgroundColor="darkBlue">
      <BackAction action={history.pop}>
        <NavigationContainer>
          <AppNavigationHeader title={messages.pgettext('keys-view', 'Restore identity')} />

          <PhraseNavigationScrollbars>
            <View.Content>
              <View.Container flexDirection="column" horizontalMargin="medium" gap="medium">
                <HeaderTitle data-testid="keys-title">
                  {messages.pgettext('keys-view', 'Restore from mnemonic')}
                </HeaderTitle>

                {success ? (
                  <FlexColumn gap="medium">
                    <Text variant="bodySmall" color="whiteAlpha80">
                      {messages.pgettext(
                        'keys-view',
                        'Identity restored. Your new Warren wallet is now active.',
                      )}
                    </Text>
                  </FlexColumn>
                ) : (
                  <FlexColumn gap="medium">
                    <DangerCallout>
                      <Text variant="bodySmallSemibold" color="white">
                        {messages.pgettext(
                          'keys-view',
                          'WARNING: This will REPLACE your current identity. Any subscription tied to the current identity will be unrecoverable.',
                        )}
                      </Text>
                    </DangerCallout>

                    <Text variant="bodySmall" color="whiteAlpha80">
                      {messages.pgettext(
                        'keys-view',
                        'Enter your recovery phrase, 12 or 24 words separated by spaces.',
                      )}
                    </Text>

                    <MnemonicTextarea
                      value={input}
                      onValueChange={setInput}
                      placeholder="abandon abandon abandon ... about"
                      invalidWord={wordCheck.invalidWord}
                      onFocusChange={wordCheck.onFocusChange}
                      data-testid="keys-restore-input"
                    />

                    <Checkbox checked={confirmed} onCheckedChange={setConfirmed}>
                      <Flex gap="small" alignItems="flex-start">
                        <Checkbox.Trigger>
                          <Checkbox.Input />
                        </Checkbox.Trigger>
                        <Checkbox.Label>
                          {messages.pgettext(
                            'keys-view',
                            'I understand this will permanently replace my current identity.',
                          )}
                        </Checkbox.Label>
                      </Flex>
                    </Checkbox>

                    {error && (
                      <Text variant="bodySmall" color="red">
                        {error}
                      </Text>
                    )}
                  </FlexColumn>
                )}
              </View.Container>
            </View.Content>
          </PhraseNavigationScrollbars>
          <PhraseFooter $inset="medium">
            {success ? (
              <Button variant="success" onClick={onDone}>
                <Button.Text>{messages.pgettext('keys-view', 'Done')}</Button.Text>
              </Button>
            ) : (
              <Button
                variant="destructive"
                disabled={!canSubmit}
                onClick={onSubmit}
                data-testid="keys-restore-submit">
                <Button.Text>
                  {submitting
                    ? messages.pgettext('keys-view', 'Restoring...')
                    : messages.pgettext('keys-view', 'Restore identity')}
                </Button.Text>
              </Button>
            )}
          </PhraseFooter>
        </NavigationContainer>
      </BackAction>
    </View>
  );
}
