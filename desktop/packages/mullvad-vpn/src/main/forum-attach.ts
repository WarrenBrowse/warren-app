import { status as grpcStatus } from '@grpc/grpc-js';

import {
  BROKER_MAX_LOG_GZ_B64_CHARS,
  ForumAttachResult,
  IForumAttachRequest,
} from '../shared/forum-attach';
import log from '../shared/logging';
import { DaemonRpc } from './daemon-rpc';
import { ALLOWED_CONNECT_HOSTS, FORUM_DEEP_LINK_SCHEME, getForumSession } from './forum-login';

/**
 * Community-forum attach-logs.
 *
 * A forum bug-report page on the connect host opens a
 * `warren://attach-logs?sid=..&topic=..&host=..` deep link. The app collects
 * the redacted problem report, shows a consent prompt (the user can view the
 * exact report first), and only on explicit approval asks the daemon to send
 * `POST /v1/forum/attach-logs` to the connect host under the wallet's forum
 * session. The daemon builds the JSON body and answers the provider's status.
 */

/** Client-side cap on the gzipped report: the server rejects bigger uploads
 * (413), so a larger payload could only produce a doomed request.
 *
 * Derived from the broker's cap, never guessed: base64 spends 4 characters per
 * 3 bytes, so 12,000,000 bytes fill the field exactly and one more byte
 * overflows it (`12 * 1024 * 1024` sat 777,216 characters over, so an at-cap
 * report was uploaded whole and then refused). This is the FIRST leg of a
 * four-leg chain, and the one that silently wins: raising the server caps
 * without this one changes nothing at all, because the app never sends the
 * bytes. The other legs are the route's body limit, the decompressed cap, and
 * Discourse's `max_attachment_size_kb`. The shared `warren-forum` crate and
 * the daemon's `sign_forum_attach_logs` gate carry the same derivation. */
export const MAX_LOG_GZ_BYTES = (BROKER_MAX_LOG_GZ_B64_CHARS / 4) * 3;

export interface ParsedForumAttach {
  sid: string;
  host: string;
  topicId: number;
}

/**
 * Parses and validates a `warren://attach-logs?sid=..&topic=..&host=..` URL.
 * Returns `undefined` for any URL that is not a well-formed, allowlisted
 * attach-logs link (wrong scheme, wrong action, bad sid, bad topic,
 * non-allowlisted host).
 */
export function parseForumAttachUrl(rawUrl: string): ParsedForumAttach | undefined {
  let url: URL;
  try {
    url = new URL(rawUrl);
  } catch {
    return undefined;
  }
  if (url.protocol !== `${FORUM_DEEP_LINK_SCHEME}:`) {
    return undefined;
  }
  // `warren://attach-logs?...` parses with host = "attach-logs" (no path).
  const action = url.hostname || url.pathname.replace(/^\/+/, '');
  if (action !== 'attach-logs') {
    return undefined;
  }
  const sid = url.searchParams.get('sid') ?? '';
  const host = url.searchParams.get('host') ?? '';
  const topic = url.searchParams.get('topic') ?? '';
  // The sid is interpolated into a signed JSON body daemon side; pin it to
  // the exact session id shape (32 lowercase hex). The daemon re-validates.
  if (!/^[0-9a-f]{32}$/.test(sid)) {
    return undefined;
  }
  // Decimal-only topic id (the regex already excludes negatives), kept
  // within Number's safe-integer range so the value survives the JS number
  // round trip to the daemon unchanged. Topic 0 is the pre-topic variant:
  // the report is still being composed and the forum binds the logs to the
  // topic after creation.
  if (!/^[0-9]+$/.test(topic)) {
    return undefined;
  }
  const topicId = Number(topic);
  if (!Number.isSafeInteger(topicId)) {
    return undefined;
  }
  if (!ALLOWED_CONNECT_HOSTS.includes(host)) {
    return undefined;
  }
  return { sid, host, topicId };
}

/**
 * Submits an APPROVED attach-logs request: the daemon sends it to the connect
 * host and answers the provider's status. Called only after the user approves
 * the consent prompt. Never throws (logged instead) so a failure cannot crash
 * the main process.
 */
export async function approveForumAttach(
  request: IForumAttachRequest,
  daemonRpc: DaemonRpc,
  logGz: Uint8Array,
): Promise<ForumAttachResult> {
  // Re-validate main-side: the renderer is trusted, but this is the security
  // boundary that has the wallet send the logs.
  if (
    !ALLOWED_CONNECT_HOSTS.includes(request.host) ||
    !/^[0-9a-f]{32}$/.test(request.sid) ||
    !Number.isSafeInteger(request.topicId) ||
    request.topicId < 0
  ) {
    log.warn('Refusing forum attach: host not allowlisted or malformed request');
    return 'error';
  }
  if (logGz.byteLength === 0) {
    log.warn('Refusing forum attach: empty log payload');
    return 'error';
  }
  if (logGz.byteLength > MAX_LOG_GZ_BYTES) {
    log.warn(`Refusing forum attach: gzipped report exceeds the ${MAX_LOG_GZ_BYTES} byte cap`);
    return 'too-large';
  }

  let answer;
  try {
    answer = await daemonRpc.signForumAttachLogs(request.sid, request.topicId, logGz);
  } catch (error) {
    // The daemon answers FAILED_PRECONDITION for one reason on this call:
    // there is no Warren identity to send as yet.
    if ((error as { code?: number }).code === grpcStatus.FAILED_PRECONDITION) {
      log.info('Forum attach: no Warren identity yet, nothing to send the report as');
      return 'no-identity';
    }
    // Never the sid or the log content (no-log policy): the status names the class.
    log.error(`Forum attach: the daemon got no answer: ${String(error)}`);
    return 'error';
  }

  switch (answer.status) {
    case 403:
      log.info('Forum attach: refused (wallet is not the topic author)');
      return 'not-author';
    case 404:
      log.info('Forum attach: session expired or unknown');
      return 'expired';
    case 413:
      log.info('Forum attach: provider refused the payload size');
      return 'too-large';
    default:
      break;
  }
  if (answer.status >= 500) {
    log.error(`Forum attach: provider failed on its own side, HTTP ${answer.status}`);
    return 'server-error';
  }
  if (answer.status < 200 || answer.status >= 300) {
    log.error(`Forum attach: provider returned HTTP ${answer.status}`);
    return 'error';
  }
  log.info('Forum attach: logs attached to the report');
  return 'attached';
}

/** The report bytes to send plus the id of the file they were read from, so
 * the caller can delete exactly that temp file afterwards (it may differ from
 * the previewed id when a fresh collection was needed). */
export interface ResolvedReport {
  bytes: Buffer;
  reportId: string;
}

/**
 * Resolves the report bytes to send on approval: the report previewed at
 * deep-link time when it still exists, otherwise a fresh collection. Retrying
 * covers both a failed deep-link collection (no previewed id) and a previewed
 * file the OS reaped before approval, so neither turns into a dead prompt.
 */
export async function resolveApprovedReport(
  reportId: string | undefined,
  collect: ReportCollector,
  walletAddress: string | undefined,
  read: (id: string) => Promise<Buffer>,
): Promise<ResolvedReport> {
  if (reportId !== undefined) {
    try {
      return { bytes: await read(reportId), reportId };
    } catch {
      // Previewed file vanished (temp reaper); fall through to re-collect.
    }
  }
  const fresh = await collect(walletAddress);
  return { bytes: await read(fresh), reportId: fresh };
}

/** Collects a report with `toRedact` removed from every log, and returns its id. */
export type ReportCollector = (toRedact: string | undefined) => Promise<string>;

/**
 * Collects the report the consent prompt previews when the deep link arrives. A failure
 * yields no id instead of an error: the prompt still shows, and approval collects again.
 */
export async function collectAttachPreview(
  collect: ReportCollector,
  walletAddress: string | undefined,
): Promise<string | undefined> {
  try {
    return await collect(walletAddress);
  } catch (error) {
    log.error(`Forum attach: could not collect the problem report: ${String(error)}`);
    return undefined;
  }
}

/**
 * Tells the connect provider the user declined, so the waiting browser page
 * stops polling and shows a "cancelled" message. Best-effort, never throws.
 */
export async function cancelForumAttach(request: IForumAttachRequest): Promise<void> {
  if (!ALLOWED_CONNECT_HOSTS.includes(request.host) || !/^[0-9a-f]{32}$/.test(request.sid)) {
    return;
  }
  try {
    await getForumSession().fetch(`https://${request.host}/v1/attach/${request.sid}/cancel`, {
      method: 'POST',
    });
  } catch (error) {
    log.error(`Forum attach: cancel notification failed: ${String(error)}`);
  }
}
