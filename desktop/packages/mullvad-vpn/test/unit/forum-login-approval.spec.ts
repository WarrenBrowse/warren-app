import { describe, expect, it, vi } from 'vitest';

import { DaemonRpc } from '../../src/main/daemon-rpc';
import { ALLOWED_CONNECT_HOSTS, approveForumLogin } from '../../src/main/forum-login';

const sid = '0123456789abcdef0123456789abcdef';
const request = { sid, host: ALLOWED_CONNECT_HOSTS[0], crossDevice: false };

/** A daemon that approves the login itself and answers the broker's reply. */
function daemonAnswering(status: number, body: string) {
  const forumLogin = vi.fn().mockResolvedValue({ status, body });
  return { forumLogin, rpc: { forumLogin } as unknown as DaemonRpc };
}

describe('approving a forum login', () => {
  // The daemon logs in to the broker under forum login v3 and sends the
  // approval itself: the main process only reads the broker's answer, so an
  // account the broker refuses the wallet signature for still signs in.
  it('asks the daemon to approve the sid and reads the answer it relays', async () => {
    const { forumLogin, rpc } = daemonAnswering(200, '{"handle":"babab-dabab-fabab"}');

    const approved = await approveForumLogin(request, rpc);

    expect(forumLogin).toHaveBeenCalledWith(sid);
    expect(approved.result).toBe('approved');
    expect(approved.identity?.handle).toBe('babab-dabab-fabab');
  });

  it('maps the refusals the daemon relays as it mapped the broker before', async () => {
    expect((await approveForumLogin(request, daemonAnswering(403, '').rpc)).result).toBe(
      'subscription-required',
    );
    expect(
      (await approveForumLogin(request, daemonAnswering(401, '{"error":"clock_skew"}').rpc)).result,
    ).toBe('clock-skew');
    expect((await approveForumLogin(request, daemonAnswering(404, '').rpc)).result).toBe('expired');
  });

  it('fails without throwing when the daemon could not reach the broker', async () => {
    const forumLogin = vi.fn().mockRejectedValue(new Error('unavailable'));

    const approved = await approveForumLogin(request, { forumLogin } as unknown as DaemonRpc);

    expect(approved.result).toBe('error');
  });

  it('never asks the daemon for a host or a sid outside the allowlist', async () => {
    const { forumLogin, rpc } = daemonAnswering(200, '{}');

    await approveForumLogin({ ...request, host: 'evil.example' }, rpc);
    await approveForumLogin({ ...request, sid: 'not-a-sid' }, rpc);

    expect(forumLogin).not.toHaveBeenCalled();
  });
});
