import fs from 'fs';
import { po } from 'gettext-parser';
import * as grpcTypes from 'management-interface/management-interface/grpc-types';
import path from 'path';
import { describe, expect, it } from 'vitest';

import { convertFromAppVersionInfo } from '../../src/main/grpc-type-convertions';
import { blockedUpdateMessage } from '../../src/renderer/components/views/blocked-update/blocked-update-message';
import versionActions from '../../src/renderer/redux/version/actions';
import versionReducer from '../../src/renderer/redux/version/reducers';

// warren-api refuses a build too old for an account that signs in with its
// post-quantum key set (`401 update_required`). The daemon reports it as an
// unsupported version that names the account, and the forced-update screen
// says why in the words every platform shares under `account_update_required`.
describe('the version info the daemon sends', () => {
  it('carries the account refusal over the wire (field 3)', () => {
    const sent = new grpcTypes.AppVersionInfo();
    sent.setSupported(false);
    sent.setAccountUpdateRequired(true);
    const received = grpcTypes.AppVersionInfo.deserializeBinary(sent.serializeBinary());

    const info = convertFromAppVersionInfo(received);

    expect(info.supported).toBe(false);
    expect(info.accountUpdateRequired).toBe(true);
  });

  it('reads no refusal from a daemon that sends none', () => {
    const sent = new grpcTypes.AppVersionInfo();
    sent.setSupported(true);

    const info = convertFromAppVersionInfo(
      grpcTypes.AppVersionInfo.deserializeBinary(sent.serializeBinary()),
    );

    expect(info.accountUpdateRequired).toBe(false);
  });
});

describe('the version state', () => {
  it('carries the account refusal the daemon reports', () => {
    const state = versionReducer(
      undefined,
      versionActions.updateLatest({ supported: false, accountUpdateRequired: true }),
    );
    expect(state.supported).toBe(false);
    expect(state.accountUpdateRequired).toBe(true);
  });

  it('reads a daemon that does not report it as no account refusal', () => {
    const refused = versionReducer(
      undefined,
      versionActions.updateLatest({ supported: false, accountUpdateRequired: true }),
    );
    const state = versionReducer(refused, versionActions.updateLatest({ supported: false }));
    expect(state.accountUpdateRequired).toBe(false);
  });
});

const LOCALES_DIR = path.resolve(import.meta.dirname, '../../locales');
const CONTEXT = 'account_update_required';
const ENGLISH =
  'Update required: this account now signs in with its post-quantum key. Update Warren to keep using it.';
// The en dash (U+2013) and the em dash (U+2014), built from their code points.
const LONG_DASHES = [String.fromCharCode(0x2013), String.fromCharCode(0x2014)];
const locales = fs
  .readdirSync(LOCALES_DIR)
  .filter((entry) => fs.statSync(path.join(LOCALES_DIR, entry)).isDirectory());

function translation(file: string): string | undefined {
  const parsed = po.parse(fs.readFileSync(file));
  return parsed.translations[CONTEXT]?.[ENGLISH]?.msgstr[0];
}

describe('the account update message', () => {
  it('is what the forced-update screen says for an account refusal, and only then', () => {
    expect(blockedUpdateMessage(true)).toBe(ENGLISH);
    expect(blockedUpdateMessage(false)).not.toBe(ENGLISH);
  });

  it('is in the template under its shared key', () => {
    const parsed = po.parse(fs.readFileSync(path.join(LOCALES_DIR, 'messages.pot')));
    expect(parsed.translations[CONTEXT]?.[ENGLISH]).toBeDefined();
  });

  it.each(locales)('is translated in %s, without a long dash', (locale) => {
    const text = translation(path.join(LOCALES_DIR, locale, 'messages.po')) ?? '';
    expect(text).not.toBe('');
    for (const dash of LONG_DASHES) {
      expect(text.includes(dash)).toBe(false);
    }
  });
});
