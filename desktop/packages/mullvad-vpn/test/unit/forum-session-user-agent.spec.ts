import fs from 'node:fs';
import path from 'node:path';

import { describe, expect, it, vi } from 'vitest';

// The session Electron would hand out names the app and its version, the
// Chrome and Electron versions and the system in its User-Agent, and the
// user's languages in its Accept-Language. The mocked app answers
// getVersion() like the real one, so a User-Agent built from it shows up in
// the assertion instead of as a crash.
const forumSession = vi.hoisted(() => ({
  setUserAgent: vi.fn(),
  fetch: vi.fn(() => Promise.resolve(new Response(null, { status: 204 }))),
}));
vi.mock('electron', () => ({
  app: { getVersion: () => '2026.12.0' },
  session: { fromPartition: () => forumSession },
}));

import { cancelForumAttach } from '../../src/main/forum-attach';
import { cancelForumLogin } from '../../src/main/forum-login';

const sid = 'a'.repeat(32);
const host = 'connect.warrenbrowse.com';

describe('the session the forum requests ride', () => {
  it('names the product as every Warren client does and no version, system or language', async () => {
    await cancelForumLogin({ sid, host, crossDevice: false });
    await cancelForumAttach({ sid, host, topicId: 1 });

    expect(forumSession.fetch).toHaveBeenCalledTimes(2);
    expect(forumSession.setUserAgent.mock.calls).toEqual([['warren-app', '*']]);
    expect(forumSession.setUserAgent.mock.invocationCallOrder[0]).toBeLessThan(
      forumSession.fetch.mock.invocationCallOrder[0],
    );
  });

  // Any other override, and any other Electron session or net request, would
  // send a User-Agent this test does not see.
  it('is the only place the app sets a User-Agent or opens a network session', () => {
    const src = path.resolve(__dirname, '../../src');
    const spellings = [
      /setUserAgent\(/,
      /userAgentFallback/,
      /\buserAgent\s*:/,
      /['"`]user-agent['"`]/i,
      /\bsession\.(fromPartition|fromPath)\(/,
      /\bnet\.(request|fetch)\(/,
    ];

    const found: string[] = [];
    const walk = (dir: string) => {
      for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
        const file = path.join(dir, entry.name);
        if (entry.isDirectory()) {
          walk(file);
        } else if (/\.(ts|tsx)$/.test(entry.name)) {
          for (const line of fs.readFileSync(file, 'utf8').split('\n')) {
            const code = line.trim();
            if (code.startsWith('//') || code.startsWith('*')) {
              continue;
            }
            if (spellings.some((spelling) => spelling.test(code))) {
              found.push(`${path.relative(src, file)}: ${code}`);
            }
          }
        }
      }
    };
    walk(src);

    expect(found).toEqual([
      "main/forum-login.ts: forumSession = session.fromPartition('warren-forum-login');",
      "main/forum-login.ts: forumSession.setUserAgent(WARREN_USER_AGENT, '*');",
    ]);
  });
});
