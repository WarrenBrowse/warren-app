import fs from 'fs';
import path from 'path';
import { describe, expect, it } from 'vitest';

const POSTINSTALL = path.resolve(__dirname, '../../../../../dist-assets/pkg-scripts/postinstall');

describe('secret storage of the macOS daemon', () => {
  // A release keeps the recovery phrase in the System Keychain, and the next release signed with
  // the same Developer ID reads it back (ci/macos-keychain-acl). The override would write it to a
  // file in the clear instead.
  it('starts the launch daemon without the plaintext storage override', () => {
    const postinstall = fs.readFileSync(POSTINSTALL, 'utf8');
    const plist = postinstall.slice(
      postinstall.indexOf('DAEMON_PLIST=$(cat <<-EOM'),
      postinstall.indexOf('</plist>'),
    );

    expect(plist).toContain('<key>ProgramArguments</key>');
    expect(plist).not.toContain('WARREN_USE_PLAINTEXT_STORAGE');
  });
});
