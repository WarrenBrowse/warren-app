import { status as grpcStatus } from '@grpc/grpc-js';
import { describe, expect, it, vi } from 'vitest';

const forumFetch = vi.hoisted(() => vi.fn());
vi.mock('../../src/main/forum-login', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../../src/main/forum-login')>()),
  getForumSession: () => ({ fetch: forumFetch }),
}));

import { DaemonRpc } from '../../src/main/daemon-rpc';
import {
  approveForumAttach,
  collectAttachPreview,
  MAX_LOG_GZ_BYTES,
  parseForumAttachUrl,
  resolveApprovedReport,
} from '../../src/main/forum-attach';
import {
  findForumDeepLinkArg,
  PENDING_ATTACH_MAX_AGE_MS,
  PendingForumRequest,
} from '../../src/main/forum-login';
import { BROKER_MAX_LOG_GZ_B64_CHARS } from '../../src/shared/forum-attach';
import { IForumAttachRequest } from '../../src/shared/forum-attach';

const sid = 'a'.repeat(32);
const good = `warren://attach-logs?sid=${sid}&topic=123&host=connect.warrenbrowse.com`;

describe('attach-logs deep link parsing', () => {
  it('accepts a well-formed allowlisted link', () => {
    expect(parseForumAttachUrl(good)).toEqual({
      sid,
      host: 'connect.warrenbrowse.com',
      topicId: 123,
    });
  });

  it('rejects a non-allowlisted host so a hostile link cannot redirect signed logs', () => {
    const evil = `warren://attach-logs?sid=${sid}&topic=123&host=evil.example.com`;
    expect(parseForumAttachUrl(evil)).toBeUndefined();
  });

  it('rejects a malformed sid (not 32 lowercase hex)', () => {
    expect(
      parseForumAttachUrl(
        'warren://attach-logs?sid=NOTHEX&topic=123&host=connect.warrenbrowse.com',
      ),
    ).toBeUndefined();
    expect(
      parseForumAttachUrl(
        `warren://attach-logs?sid=${'A'.repeat(32)}&topic=123&host=connect.warrenbrowse.com`,
      ),
    ).toBeUndefined();
  });

  it('accepts topic 0 (pre-topic session: logs sent while the report is being composed)', () => {
    expect(
      parseForumAttachUrl(`warren://attach-logs?sid=${sid}&topic=0&host=connect.warrenbrowse.com`),
    ).toEqual({
      sid,
      host: 'connect.warrenbrowse.com',
      topicId: 0,
    });
  });

  it('rejects a malformed topic (non-decimal, negative, or beyond safe bounds)', () => {
    for (const topic of ['', 'abc', '-1', '1.5', '0x10', '9007199254740993']) {
      expect(
        parseForumAttachUrl(
          `warren://attach-logs?sid=${sid}&topic=${topic}&host=connect.warrenbrowse.com`,
        ),
      ).toBeUndefined();
    }
  });

  it('rejects the wrong scheme or action', () => {
    expect(
      parseForumAttachUrl(`https://attach-logs?sid=${sid}&topic=1&host=connect.warrenbrowse.com`),
    ).toBeUndefined();
    expect(
      parseForumAttachUrl(`warren://forum-login?sid=${sid}&topic=1&host=connect.warrenbrowse.com`),
    ).toBeUndefined();
  });

  it('rejects a non-URL string without throwing', () => {
    expect(parseForumAttachUrl('not a url')).toBeUndefined();
  });
});

describe('forum deep link argv detection', () => {
  const login = `warren://forum-login?sid=${sid}&host=connect.warrenbrowse.com`;

  it('finds either deep link kind among process argv (Windows/Linux delivery)', () => {
    expect(findForumDeepLinkArg(['/path/to/app', '--flag', login])).toBe(login);
    expect(findForumDeepLinkArg(['/path/to/app', '--flag', good])).toBe(good);
    expect(findForumDeepLinkArg(['/path/to/app', '--flag'])).toBeUndefined();
  });
});

describe('pending forum request buffer', () => {
  const request: IForumAttachRequest = {
    sid,
    host: 'connect.warrenbrowse.com',
    topicId: 123,
    reportId: '123e4567-e89b-12d3-a456-426614174000',
  };

  it('keeps an unanswered request until cleared', () => {
    const pending = new PendingForumRequest<IForumAttachRequest>(PENDING_ATTACH_MAX_AGE_MS);
    pending.set(request, 1000);
    expect(pending.get(2000)).toEqual(request);
    pending.clear();
    expect(pending.get(2000)).toBeUndefined();
  });

  it('expires a request buffered longer than the server session TTL', () => {
    const pending = new PendingForumRequest<IForumAttachRequest>(PENDING_ATTACH_MAX_AGE_MS);
    pending.set(request, 1000);
    expect(pending.get(1000 + PENDING_ATTACH_MAX_AGE_MS + 1)).toBeUndefined();
  });

  it('hands back a request it drops by replacement or expiry, so its report can be deleted', () => {
    const discarded: IForumAttachRequest[] = [];
    const pending = new PendingForumRequest<IForumAttachRequest>(PENDING_ATTACH_MAX_AGE_MS, (old) =>
      discarded.push(old),
    );
    const second = { ...request, reportId: '223e4567-e89b-12d3-a456-426614174000' };

    pending.set(request, 1000);
    pending.set(second, 2000);
    pending.get(2000 + PENDING_ATTACH_MAX_AGE_MS + 1);

    expect(discarded).toEqual([request, second]);
  });

  it('does not hand back a request the caller cleared after answering it', () => {
    const discarded: IForumAttachRequest[] = [];
    const pending = new PendingForumRequest<IForumAttachRequest>(PENDING_ATTACH_MAX_AGE_MS, (old) =>
      discarded.push(old),
    );

    pending.set(request, 1000);
    pending.clear();
    pending.set(request, 2000);

    expect(discarded).toEqual([]);
  });

  it('takes its max age from the caller, since login and attach sessions differ', () => {
    // One shared constant mirrored neither: connect expires a login session
    // after 5 minutes and an attach session after 30, so a single value both
    // showed doomed login prompts and dropped attach requests still live
    // server-side.
    const shortLived = new PendingForumRequest<IForumAttachRequest>(5 * 60 * 1000);
    shortLived.set(request, 0);
    expect(shortLived.get(5 * 60 * 1000 + 1)).toBeUndefined();

    const longLived = new PendingForumRequest<IForumAttachRequest>(30 * 60 * 1000);
    longLived.set(request, 0);
    expect(longLived.get(20 * 60 * 1000)).toEqual(request);
  });
});

describe('approveForumAttach validation', () => {
  const request: IForumAttachRequest = {
    sid,
    host: 'connect.warrenbrowse.com',
    topicId: 123,
    reportId: '123e4567-e89b-12d3-a456-426614174000',
  };
  const makeDaemon = () => {
    const signForumAttachLogs = vi.fn();
    return { rpc: { signForumAttachLogs } as unknown as DaemonRpc, signForumAttachLogs };
  };

  it('refuses a non-allowlisted host without touching the daemon', async () => {
    const { rpc, signForumAttachLogs } = makeDaemon();
    const result = await approveForumAttach(
      { ...request, host: 'evil.example.com' },
      rpc,
      new Uint8Array(8),
    );
    expect(result).toBe('error');
    expect(signForumAttachLogs).not.toHaveBeenCalled();
  });

  it('refuses a malformed sid without touching the daemon', async () => {
    const { rpc, signForumAttachLogs } = makeDaemon();
    const result = await approveForumAttach(
      { ...request, sid: 'A'.repeat(32) },
      rpc,
      new Uint8Array(8),
    );
    expect(result).toBe('error');
    expect(signForumAttachLogs).not.toHaveBeenCalled();
  });

  it('refuses an oversized gzip client-side instead of sending a doomed request', async () => {
    const { rpc, signForumAttachLogs } = makeDaemon();
    const result = await approveForumAttach(request, rpc, new Uint8Array(MAX_LOG_GZ_BYTES + 1));
    expect(result).toBe('too-large');
    expect(signForumAttachLogs).not.toHaveBeenCalled();
  });

  it('caps the gzip where its base64 field exactly fills the broker cap', () => {
    // warren-connect measures the base64 FIELD (MAX_LOG_GZ_B64_CHARS =
    // 16,000,000). An at-cap gzip must fit it, or the guard here lets a full
    // upload through to a 413; the next byte must overflow it, or the cap is
    // needlessly low.
    const brokerMaxB64Chars = 16_000_000;
    const encodedLength = (bytes: number) => Math.ceil(bytes / 3) * 4;
    expect(encodedLength(MAX_LOG_GZ_BYTES)).toBeLessThanOrEqual(brokerMaxB64Chars);
    expect(encodedLength(MAX_LOG_GZ_BYTES + 1)).toBeGreaterThan(brokerMaxB64Chars);
    expect(Buffer.from(new Uint8Array(MAX_LOG_GZ_BYTES)).toString('base64').length).toBe(
      encodedLength(MAX_LOG_GZ_BYTES),
    );
  });

  it('refuses an empty gzip without touching the daemon', async () => {
    const { rpc, signForumAttachLogs } = makeDaemon();
    const result = await approveForumAttach(request, rpc, new Uint8Array(0));
    expect(result).toBe('error');
    expect(signForumAttachLogs).not.toHaveBeenCalled();
  });

  it('accepts a pre-topic request (topicId 0) and asks the daemon to sign it', async () => {
    const { rpc, signForumAttachLogs } = makeDaemon();
    signForumAttachLogs.mockRejectedValue(new Error('no identity'));
    const logGz = new Uint8Array(8);
    const result = await approveForumAttach({ ...request, topicId: 0 }, rpc, logGz);
    expect(signForumAttachLogs).toHaveBeenCalledWith(sid, 0, logGz);
    expect(result).toBe('error');
  });

  it('refuses a negative topicId without touching the daemon', async () => {
    const { rpc, signForumAttachLogs } = makeDaemon();
    const result = await approveForumAttach({ ...request, topicId: -1 }, rpc, new Uint8Array(8));
    expect(result).toBe('error');
    expect(signForumAttachLogs).not.toHaveBeenCalled();
  });
});

describe('approveForumAttach failure mapping', () => {
  const request: IForumAttachRequest = {
    sid,
    host: 'connect.warrenbrowse.com',
    topicId: 123,
  };
  // The daemon sends the request itself, under the wallet's forum session,
  // and answers the connect host's status: the app never posts it.
  const daemonAnswering = (status: number) =>
    ({
      signForumAttachLogs: vi.fn().mockResolvedValue({ status, body: '{}' }),
    }) as unknown as DaemonRpc;

  it('names the missing identity instead of asking a first-run user to retry', async () => {
    // The daemon answers FAILED_PRECONDITION for exactly one reason here: no
    // Warren identity to send as. "Try again in a moment" sends that user
    // round a loop that time alone never closes.
    const rpc = {
      signForumAttachLogs: vi.fn().mockRejectedValue({ code: grpcStatus.FAILED_PRECONDITION }),
    } as unknown as DaemonRpc;
    expect(await approveForumAttach(request, rpc, new Uint8Array(8))).toBe('no-identity');
    expect(forumFetch).not.toHaveBeenCalled();
  });

  it('maps a provider 5xx to a server failure, not to the reporter s machine', async () => {
    expect(await approveForumAttach(request, daemonAnswering(502), new Uint8Array(8))).toBe(
      'server-error',
    );
  });

  it('keeps a refused request generic', async () => {
    expect(await approveForumAttach(request, daemonAnswering(400), new Uint8Array(8))).toBe(
      'error',
    );
  });

  it('maps the provider refusals the daemon relays', async () => {
    expect(await approveForumAttach(request, daemonAnswering(403), new Uint8Array(8))).toBe(
      'not-author',
    );
    expect(await approveForumAttach(request, daemonAnswering(404), new Uint8Array(8))).toBe(
      'expired',
    );
    expect(await approveForumAttach(request, daemonAnswering(413), new Uint8Array(8))).toBe(
      'too-large',
    );
  });

  it('reports a delivered report as attached, sent by the daemon alone', async () => {
    forumFetch.mockClear();
    expect(await approveForumAttach(request, daemonAnswering(200), new Uint8Array(8))).toBe(
      'attached',
    );
    expect(forumFetch).not.toHaveBeenCalled();
  });

  it('keeps an unanswered broker generic', async () => {
    const rpc = {
      signForumAttachLogs: vi.fn().mockRejectedValue({ code: grpcStatus.UNAVAILABLE }),
    } as unknown as DaemonRpc;
    expect(await approveForumAttach(request, rpc, new Uint8Array(8))).toBe('error');
  });
});

describe('resolveApprovedReport', () => {
  it('reads the previewed report without collecting a new one', async () => {
    const collect = vi.fn(() => Promise.resolve('fresh-id'));
    const read = vi.fn((id: string) => Promise.resolve(Buffer.from(`report:${id}`)));
    const report = await resolveApprovedReport('previewed-id', collect, undefined, read);
    expect(report.bytes.toString()).toBe('report:previewed-id');
    expect(report.reportId).toBe('previewed-id');
    expect(collect).not.toHaveBeenCalled();
  });

  it('collects a fresh report when the deep-link collection had failed', async () => {
    const collect = vi.fn(() => Promise.resolve('fresh-id'));
    const read = vi.fn((id: string) => Promise.resolve(Buffer.from(`report:${id}`)));
    const report = await resolveApprovedReport(undefined, collect, undefined, read);
    expect(report.bytes.toString()).toBe('report:fresh-id');
    expect(report.reportId).toBe('fresh-id');
    expect(collect).toHaveBeenCalledOnce();
  });

  it('re-collects when the previewed report file has vanished', async () => {
    const collect = vi.fn(() => Promise.resolve('fresh-id'));
    const read = vi.fn((id: string) =>
      id === 'previewed-id'
        ? Promise.reject(new Error('ENOENT'))
        : Promise.resolve(Buffer.from(`report:${id}`)),
    );
    const report = await resolveApprovedReport('previewed-id', collect, undefined, read);
    expect(report.bytes.toString()).toBe('report:fresh-id');
    expect(report.reportId).toBe('fresh-id');
    expect(collect).toHaveBeenCalledOnce();
  });

  it('asks the collector to redact the wallet address on a fresh collection', async () => {
    const collect = vi.fn((_toRedact: string | undefined) => Promise.resolve('fresh-id'));
    const read = vi.fn((id: string) => Promise.resolve(Buffer.from(`report:${id}`)));
    await resolveApprovedReport(undefined, collect, 'wb-address', read);
    expect(collect).toHaveBeenCalledWith('wb-address');
  });

  it('propagates a failed retry so approve surfaces an error', async () => {
    const collect = vi.fn(() => Promise.reject(new Error('collector missing')));
    const read = vi.fn();
    await expect(resolveApprovedReport(undefined, collect, undefined, read)).rejects.toThrow();
    expect(read).not.toHaveBeenCalled();
  });
});

describe('the gzip cap the app enforces before it sends', () => {
  it('is the broker character cap translated, never a guess', () => {
    // The same log crosses two contracts: raw gzip on the way to the daemon,
    // base64 inside the signed body coming back, and the gRPC receive limit is
    // sized off the same shared constant. Deriving both from one number is
    // what stops the app sending bytes no answer can come back through.
    expect(MAX_LOG_GZ_BYTES).toBe((BROKER_MAX_LOG_GZ_B64_CHARS / 4) * 3);
  });
});

describe('collectAttachPreview', () => {
  it('asks the collector to redact the wallet address', async () => {
    const collect = vi.fn((_toRedact: string | undefined) => Promise.resolve('previewed-id'));
    await expect(collectAttachPreview(collect, 'wb-address')).resolves.toBe('previewed-id');
    expect(collect).toHaveBeenCalledWith('wb-address');
  });

  it('still lets the prompt show when the collection fails', async () => {
    const collect = vi.fn((_toRedact: string | undefined) =>
      Promise.reject(new Error('collector missing')),
    );
    await expect(collectAttachPreview(collect, 'wb-address')).resolves.toBeUndefined();
  });
});
