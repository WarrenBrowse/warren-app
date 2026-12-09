import { status as grpcStatus } from '@grpc/grpc-js';
import { afterEach, describe, expect, it, vi } from 'vitest';

const forumFetch = vi.hoisted(() => vi.fn());
vi.mock('../../src/main/forum-login', async (importOriginal) => ({
  ...(await importOriginal<typeof import('../../src/main/forum-login')>()),
  getForumSession: () => ({ fetch: forumFetch }),
}));

import { DaemonRpc } from '../../src/main/daemon-rpc';
import { MAX_LOG_GZ_BYTES } from '../../src/main/forum-attach';
import {
  buildForumReportJson,
  desktopOsVersion,
  ForumReportFacts,
  forumReportLogsResultForResponse,
  forumReportPlatform,
  forumReportResultForResponse,
  reportSaveFileName,
  sendForumReport,
  sendForumReportLogs,
} from '../../src/main/forum-report';
import { IForumReportForm } from '../../src/shared/forum-report';
import { ForumOutcomesFixture, loadClientRules, skippedOnDesktop } from './client-rules';

const facts: ForumReportFacts = {
  platform: 'android',
  appVersion: '1.2.3',
  osVersion: 'Android 15 (API 35)',
  locale: 'en',
};

const form: IForumReportForm = {
  area: 'connection',
  frequency: 'sometimes',
  whatHappened: 'Cannot connect after the update, the app stays on Connecting.',
  steps: 'Open the app\nTap Connect',
  includeLogs: true,
};

describe('the report body fields', () => {
  it('are the connect contract fields the shared vector pins, under their wire names', () => {
    // `fields` of the `report_with_log` request in
    // `vectors/forum_login_v1.json`: the same object the Android app assembles
    // and the daemon signs, so the desktop cannot file a report the broker
    // reads differently.
    expect(JSON.parse(buildForumReportJson(form, facts))).toEqual({
      app_version: '1.2.3',
      area: 'connection',
      frequency: 'sometimes',
      locale: 'en',
      os_version: 'Android 15 (API 35)',
      platform: 'android',
      steps: 'Open the app\nTap Connect',
      what_happened: 'Cannot connect after the update, the app stays on Connecting.',
    });
  });

  it('never carry a log field of their own, which the daemon adds', () => {
    expect(JSON.parse(buildForumReportJson(form, facts))).not.toHaveProperty('log_gz_b64');
  });

  it('leave out the area and the frequency the reporter did not pick', () => {
    // The broker files a report without them; a value picked for the form's
    // sake would read to the support team as the reporter's own answer.
    const fields = JSON.parse(
      buildForumReportJson({ ...form, area: undefined, frequency: undefined }, facts),
    );
    expect(fields).not.toHaveProperty('area');
    expect(fields).not.toHaveProperty('frequency');
    expect(fields.what_happened).toBe(form.whatHappened);
  });

  it('omit blank steps instead of sending an empty field, and trim the texts', () => {
    const fields = JSON.parse(
      buildForumReportJson({ ...form, steps: '  \n', whatHappened: '  padded  ' }, facts),
    );
    expect(fields).not.toHaveProperty('steps');
    expect(fields.what_happened).toBe('padded');
    expect(
      JSON.parse(buildForumReportJson({ ...form, steps: undefined }, facts)),
    ).not.toHaveProperty('steps');
  });

  it('clip the machine facts to the broker cap and keep the locale to its shape', () => {
    const fields = JSON.parse(
      buildForumReportJson(form, {
        ...facts,
        appVersion: 'v'.repeat(100),
        osVersion: 'o'.repeat(100),
        locale: 'zh_Hans-CN.UTF-8@collation',
      }),
    );
    expect(fields.app_version).toHaveLength(80);
    expect(fields.os_version).toHaveLength(80);
    // Letters and dashes only, at most 10 of them: the broker refuses the
    // whole report (422) for a locale outside that shape.
    expect(fields.locale).toBe('zhHans-CNU');
  });

  it('drop a locale too short to be one rather than fail the report on it', () => {
    expect(JSON.parse(buildForumReportJson(form, { ...facts, locale: '' }))).not.toHaveProperty(
      'locale',
    );
    expect(JSON.parse(buildForumReportJson(form, { ...facts, locale: '1' }))).not.toHaveProperty(
      'locale',
    );
  });

  it('spell the device line per operating system, within the fact cap', () => {
    expect(desktopOsVersion('darwin', '25.6.0', 'arm64')).toBe('macOS (Darwin 25.6.0, arm64)');
    expect(desktopOsVersion('win32', '10.0.22631', 'x64')).toBe('Windows 10.0.22631 (x64)');
    expect(desktopOsVersion('linux', '6.8.0-45-generic', 'x64')).toBe(
      'Linux 6.8.0-45-generic (x64)',
    );
  });

  it('name the desktop platforms by the forum tags and nothing else', () => {
    expect(forumReportPlatform('darwin')).toBe('macos');
    expect(forumReportPlatform('win32')).toBe('windows');
    expect(forumReportPlatform('linux')).toBe('linux');
    expect(forumReportPlatform('freebsd')).toBeUndefined();
  });
});

describe('the report outcome table', () => {
  const fixture = loadClientRules<ForumOutcomesFixture>('forum_outcomes.json');

  // Without these two, the cheapest way to make a diverging arm green again is
  // to add `"skip": ["desktop"]` to its case: the suite would pass while the
  // desktop quietly stopped implementing the shared table, and only a
  // hand-maintained README row would say so.
  it('leaves no desktop skip on a report case: the desktop knows every report kind', () => {
    expect(fixture.report.cases.filter(skippedOnDesktop)).toEqual([]);
  });

  it('classes every pinned broker answer as the shared fixture says', () => {
    const cases = fixture.report.cases.filter((c) => !skippedOnDesktop(c));
    expect(cases.length).toBeGreaterThanOrEqual(10);
    for (const fixtureCase of cases) {
      const result = forumReportResultForResponse(fixtureCase.status, fixtureCase.body);
      const expected = fixtureCase.expect;
      expect(result.kind, fixtureCase.name).toBe(expected.kind);
      if (result.kind === 'created') {
        expect(result.topicId, fixtureCase.name).toBe(expected.topic_id);
        expect(result.topicUrl, fixtureCase.name).toBe(expected.topic_url ?? undefined);
        expect(result.logs, fixtureCase.name).toBe(expected.logs);
        expect(result.identity?.handle, fixtureCase.name).toBe(expected.handle);
        if (expected.handle !== undefined) {
          expect(result.identity?.notifySlot, fixtureCase.name).toBe(expected.notify_slot ?? null);
        }
      }
      if (result.kind === 'failed') {
        expect(result.reason, fixtureCase.name).toBe(expected.reason);
      }
    }
  });
});

describe('the one-shot sign-in link of a created report', () => {
  const created = (loginUrl: string) =>
    forumReportResultForResponse(
      201,
      JSON.stringify({ status: 'created', topic_id: 9, logs: 'none', login_url: loginUrl }),
    );

  it('is kept when it is the connect sign-in page with its fragment', () => {
    const url = 'https://connect.warrenbrowse.com/report-login#t=abc_DEF-123&topic=9';
    expect(created(url)).toMatchObject({ kind: 'created', topicId: 9, loginUrl: url });
  });

  it('is dropped anywhere else, so a steered answer cannot become the link the app opens', () => {
    for (const url of [
      'http://connect.warrenbrowse.com/report-login#t=a',
      'https://connect.warrenbrowse.com.evil.example/report-login#t=a',
      'https://user@connect.warrenbrowse.com/report-login#t=a',
      'https://connect.warrenbrowse.com:8443/report-login#t=a',
      'https://connect.warrenbrowse.com/sso#t=a',
      'https://connect.warrenbrowse.com/report-login?t=a',
      'https://forum.warrenbrowse.com/report-login#t=a',
    ]) {
      const result = created(url);
      expect(result.kind, url).toBe('created');
      expect(result, url).not.toHaveProperty('loginUrl');
    }
  });
});

describe('the answer to new logs for a topic', () => {
  it('classes every broker answer', () => {
    expect(forumReportLogsResultForResponse(200, '{"status":"attached"}')).toEqual({
      kind: 'attached',
    });
    expect(forumReportLogsResultForResponse(403, '{"error":"not_author"}')).toEqual({
      kind: 'not-author',
    });
    expect(forumReportLogsResultForResponse(403, 'subscription required')).toEqual({
      kind: 'subscription-required',
    });
    expect(forumReportLogsResultForResponse(409, '{"error":"topic_closed"}')).toEqual({
      kind: 'topic-closed',
    });
    expect(forumReportLogsResultForResponse(401, '{"error":"clock_skew"}')).toEqual({
      kind: 'clock-skew',
    });
    expect(forumReportLogsResultForResponse(401, 'unauthorized')).toEqual({
      kind: 'failed',
      reason: 'http-401',
    });
    expect(forumReportLogsResultForResponse(413, '')).toEqual({ kind: 'too-large' });
    expect(forumReportLogsResultForResponse(429, '')).toEqual({ kind: 'rate-limited' });
    expect(forumReportLogsResultForResponse(502, '')).toEqual({ kind: 'server-error' });
    expect(forumReportLogsResultForResponse(404, '')).toEqual({
      kind: 'failed',
      reason: 'http-404',
    });
  });
});

const grpcError = (code: grpcStatus, message = '') => Object.assign(new Error(message), { code });

describe('sending new logs for a topic', () => {
  // The daemon sends the logs itself, under the wallet's forum session, and
  // answers the connect host's status and body.
  const makeDaemon = () => {
    const signForumReportLogs = vi
      .fn()
      .mockResolvedValue({ status: 200, body: '{"status":"attached"}' });
    return { rpc: { signForumReportLogs } as unknown as DaemonRpc, signForumReportLogs };
  };

  afterEach(() => forumFetch.mockReset());

  it('has the daemon send the logs and maps its answer, posting nothing itself', async () => {
    const { rpc, signForumReportLogs } = makeDaemon();
    const logGz = new Uint8Array([0x1f, 0x8b]);
    expect(await sendForumReportLogs(42, logGz, rpc)).toEqual({ kind: 'attached' });
    expect(signForumReportLogs).toHaveBeenCalledWith(42, logGz);
    expect(forumFetch).not.toHaveBeenCalled();
  });

  it('refuses a gzip over the cap before the daemon or the network see it', async () => {
    const { rpc, signForumReportLogs } = makeDaemon();
    expect(await sendForumReportLogs(42, new Uint8Array(MAX_LOG_GZ_BYTES + 1), rpc)).toEqual({
      kind: 'too-large',
    });
    expect(signForumReportLogs).not.toHaveBeenCalled();
    expect(forumFetch).not.toHaveBeenCalled();
  });

  it('names a daemon without an identity, and a network failure as transport', async () => {
    const { rpc } = makeDaemon();
    (rpc.signForumReportLogs as ReturnType<typeof vi.fn>).mockRejectedValueOnce(
      Object.assign(new Error('x'), { code: grpcStatus.FAILED_PRECONDITION }),
    );
    expect(await sendForumReportLogs(42, new Uint8Array(2), rpc)).toEqual({ kind: 'no-identity' });
    (rpc.signForumReportLogs as ReturnType<typeof vi.fn>).mockRejectedValueOnce(
      grpcError(grpcStatus.UNAVAILABLE, 'warren-connect went unanswered'),
    );
    expect(await sendForumReportLogs(42, new Uint8Array(2), rpc)).toEqual({
      kind: 'failed',
      reason: 'transport',
    });
  });

  it('names a deadline run out on the logs as the upload', async () => {
    const { rpc } = makeDaemon();
    (rpc.signForumReportLogs as ReturnType<typeof vi.fn>).mockRejectedValueOnce(
      grpcError(grpcStatus.DEADLINE_EXCEEDED, 'warren-connect did not answer in time'),
    );
    expect(await sendForumReportLogs(42, new Uint8Array(2), rpc)).toEqual({
      kind: 'failed',
      reason: 'upload-timeout',
    });
  });
});

describe('sending a report', () => {
  // The daemon files the report itself, under the wallet's forum session,
  // and answers the connect host's status and body.
  const makeDaemon = () => {
    const signForumReport = vi.fn();
    return { rpc: { signForumReport } as unknown as DaemonRpc, signForumReport };
  };
  const answering = (rpc: DaemonRpc, status: number, body: string) =>
    (rpc.signForumReport as ReturnType<typeof vi.fn>).mockResolvedValue({ status, body });

  afterEach(() => forumFetch.mockReset());

  it('refuses a gzip over the cap before the daemon or the network see it', async () => {
    const { rpc, signForumReport } = makeDaemon();
    const result = await sendForumReport(form, new Uint8Array(MAX_LOG_GZ_BYTES + 1), facts, rpc);
    expect(result).toEqual({ kind: 'too-large' });
    expect(signForumReport).not.toHaveBeenCalled();
    expect(forumFetch).not.toHaveBeenCalled();
  });

  it('has the daemon file the report and maps its answer, posting nothing itself', async () => {
    const { rpc, signForumReport } = makeDaemon();
    answering(
      rpc,
      201,
      '{"status":"created","topic_id":4242,"topic_url":"https://forum.warrenbrowse.com/t/4242","logs":"attached","handle":"jugop-lobab-virar","notify_slot":1}',
    );
    const logGz = new Uint8Array([0x1f, 0x8b, 0x08]);
    const result = await sendForumReport(form, logGz, facts, rpc);
    expect(result).toEqual({
      kind: 'created',
      topicId: 4242,
      topicUrl: 'https://forum.warrenbrowse.com/t/4242',
      logs: 'attached',
      identity: { handle: 'jugop-lobab-virar', notifySlot: 1 },
    });
    expect(signForumReport).toHaveBeenCalledWith(buildForumReportJson(form, facts), logGz);
    expect(forumFetch).not.toHaveBeenCalled();
  });

  it('hands the daemon an empty gzip for a report without logs', async () => {
    const { rpc, signForumReport } = makeDaemon();
    answering(rpc, 201, '{"status":"created","topic_id":7,"logs":"none"}');
    const result = await sendForumReport({ ...form, includeLogs: false }, undefined, facts, rpc);
    expect(result).toEqual({ kind: 'created', topicId: 7, logs: 'none' });
    expect(signForumReport).toHaveBeenCalledWith(expect.any(String), new Uint8Array(0));
  });

  it('names a daemon without an identity instead of a generic failure', async () => {
    const { rpc } = makeDaemon();
    (rpc.signForumReport as ReturnType<typeof vi.fn>).mockRejectedValue(
      grpcError(grpcStatus.FAILED_PRECONDITION, 'no Warren identity bootstrapped'),
    );
    expect(await sendForumReport(form, undefined, facts, rpc)).toEqual({ kind: 'no-identity' });
    expect(forumFetch).not.toHaveBeenCalled();
  });

  it('maps a daemon refusal of the fields to invalid and any other daemon error to build', async () => {
    const { rpc } = makeDaemon();
    (rpc.signForumReport as ReturnType<typeof vi.fn>).mockRejectedValueOnce(
      grpcError(grpcStatus.INVALID_ARGUMENT, 'report_json must be a JSON object'),
    );
    expect(await sendForumReport(form, undefined, facts, rpc)).toEqual({ kind: 'invalid' });
    (rpc.signForumReport as ReturnType<typeof vi.fn>).mockRejectedValueOnce(
      grpcError(grpcStatus.INTERNAL, 'daemon gone'),
    );
    expect(await sendForumReport(form, undefined, facts, rpc)).toEqual({
      kind: 'failed',
      reason: 'build',
    });
  });

  it('classes the broker answers through the shared table', async () => {
    const { rpc } = makeDaemon();
    answering(rpc, 403, '');
    expect(await sendForumReport(form, undefined, facts, rpc)).toEqual({
      kind: 'subscription-required',
    });
    answering(rpc, 413, '');
    expect(await sendForumReport(form, new Uint8Array(3), facts, rpc)).toEqual({
      kind: 'too-large',
    });
    answering(rpc, 502, '');
    expect(await sendForumReport(form, undefined, facts, rpc)).toEqual({ kind: 'server-error' });
  });

  it('classes an unanswered broker as transport', async () => {
    const { rpc } = makeDaemon();
    (rpc.signForumReport as ReturnType<typeof vi.fn>).mockRejectedValue(
      grpcError(grpcStatus.UNAVAILABLE, 'warren-connect went unanswered'),
    );
    expect(await sendForumReport(form, new Uint8Array(3), facts, rpc)).toEqual({
      kind: 'failed',
      reason: 'transport',
    });
  });

  it('names a deadline run out with logs attached as the upload, and without them as transport', async () => {
    // A deadline run out WITH logs is the uplink, not the network: the form
    // offers the resend without them on this reason.
    const { rpc } = makeDaemon();
    (rpc.signForumReport as ReturnType<typeof vi.fn>).mockRejectedValue(
      grpcError(grpcStatus.DEADLINE_EXCEEDED, 'warren-connect did not answer in time'),
    );
    expect(await sendForumReport(form, new Uint8Array(3), facts, rpc)).toEqual({
      kind: 'failed',
      reason: 'upload-timeout',
    });
    expect(await sendForumReport({ ...form, includeLogs: false }, undefined, facts, rpc)).toEqual({
      kind: 'failed',
      reason: 'transport',
    });
  });
});

describe('the file name a saved report is offered under', () => {
  it('names the app and the moment, down to the second', () => {
    // Two saves in the same minute must not offer the same name, and the
    // support staff reading an attached file want the moment it was taken.
    expect(reportSaveFileName(new Date(2026, 8, 3, 21, 44, 33))).toBe(
      'warren-report-2026-09-03-214433.log',
    );
  });

  it('carries nothing a file system refuses', () => {
    // Windows refuses `:` in a name, and an ISO timestamp is full of them:
    // the save dialog then opened on a name the person had to fix by hand.
    const name = reportSaveFileName(new Date(2026, 0, 9, 7, 5, 2));
    expect(name).toBe('warren-report-2026-01-09-070502.log');
    expect(name).not.toMatch(/[:/\\]/);
  });
});
