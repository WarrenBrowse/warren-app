import fs from 'fs';
import { po } from 'gettext-parser';
import * as grpcTypes from 'management-interface/management-interface/grpc-types';
import path from 'path';
import { describe, expect, it } from 'vitest';

import { convertFromWarrenStatus } from '../../src/main/grpc-type-convertions';
import { accountClosedMessage } from '../../src/renderer/components/views/login/account-closed-message';

// warren-api answers `401 account_closed` once the account moved to another
// recovery phrase. The daemon disconnects, logs the wallet out of this device
// and raises `account_closed` in its status; the login screen then says why in
// the words every platform shares under `account_closed`.
describe('the status the daemon sends', () => {
  it('carries the closed account over the wire (field 23)', () => {
    const sent = new grpcTypes.WarrenStatus();
    sent.setAccountClosed(true);
    const received = grpcTypes.WarrenStatus.deserializeBinary(sent.serializeBinary());

    expect(convertFromWarrenStatus(received).accountClosed).toBe(true);
  });

  it('reads no closed account from a daemon that sends none', () => {
    const received = grpcTypes.WarrenStatus.deserializeBinary(
      new grpcTypes.WarrenStatus().serializeBinary(),
    );

    expect(convertFromWarrenStatus(received).accountClosed).toBe(false);
  });
});

const LOCALES_DIR = path.resolve(import.meta.dirname, '../../locales');
const CONTEXT = 'account_closed';
const ENGLISH =
  'This account moved to another recovery phrase. Sign in with the new phrase to keep using Warren.';
const FRENCH =
  'Ce compte a été déplacé vers une autre phrase de récupération. Connectez-vous avec la nouvelle phrase pour continuer à utiliser Warren.';
// The en dash (U+2013) and the em dash (U+2014), built from their code points.
const LONG_DASHES = [String.fromCharCode(0x2013), String.fromCharCode(0x2014)];
const locales = fs
  .readdirSync(LOCALES_DIR)
  .filter((entry) => fs.statSync(path.join(LOCALES_DIR, entry)).isDirectory());

function translation(file: string): string | undefined {
  const parsed = po.parse(fs.readFileSync(file));
  return parsed.translations[CONTEXT]?.[ENGLISH]?.msgstr[0];
}

describe('the login screen after an account_closed refusal', () => {
  it('says the account moved, under its shared key', () => {
    expect(accountClosedMessage({ accountClosed: true })).toBe(ENGLISH);
  });

  it('says nothing of it otherwise', () => {
    expect(accountClosedMessage({ accountClosed: false })).toBeUndefined();
    expect(accountClosedMessage(undefined)).toBeUndefined();
  });

  it('is in the template under its shared key', () => {
    const parsed = po.parse(fs.readFileSync(path.join(LOCALES_DIR, 'messages.pot')));
    expect(parsed.translations[CONTEXT]?.[ENGLISH]).toBeDefined();
  });

  it('reads in French the words the product chose', () => {
    expect(translation(path.join(LOCALES_DIR, 'fr', 'messages.po'))).toBe(FRENCH);
  });

  it.each(locales)('is translated in %s, without a long dash', (locale) => {
    const text = translation(path.join(LOCALES_DIR, locale, 'messages.po')) ?? '';
    expect(text).not.toBe('');
    for (const dash of LONG_DASHES) {
      expect(text.includes(dash)).toBe(false);
    }
  });
});
