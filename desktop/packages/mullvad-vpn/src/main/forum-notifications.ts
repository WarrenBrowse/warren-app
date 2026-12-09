import { ForumNotificationsResult, parseForumNotifications } from '../shared/forum-notifications';
import log from '../shared/logging';
import { DaemonRpc } from './daemon-rpc';

// Reading the user's own forum notifications, for the activity panel.
//
// Called when the user opens the panel, never on a timer. The badge itself
// comes from the broadcast digest, which asks the server nothing about
// anybody, so this is the only request tied to an account and it happens
// only when the user asks to see the content.
//
// The daemon sends the request itself, under the wallet's forum session, and
// answers the connect host's status and body: the request names no account,
// so there is nothing here that could be pointed at somebody else.

export async function fetchForumNotifications(
  daemonRpc: DaemonRpc,
): Promise<ForumNotificationsResult> {
  let answer;
  try {
    answer = await daemonRpc.signForumNotifications();
  } catch (error) {
    log.error(`Forum notifications: the daemon got no answer: ${String(error)}`);
    return { result: 'error' };
  }
  if (!isSuccess(answer.status)) {
    log.error(`Forum notifications: provider returned HTTP ${answer.status}`);
    return { result: 'error' };
  }
  try {
    return { result: 'ok', notifications: parseForumNotifications(JSON.parse(answer.body)) };
  } catch (error) {
    // Never the body: it carries the user's own forum content.
    log.error(`Forum notifications: unreadable answer: ${String(error)}`);
    return { result: 'error' };
  }
}

/**
 * Marks the caller's own list as seen, which is what opening the forum bell
 * does there.
 */
export async function markForumNotificationsSeen(daemonRpc: DaemonRpc): Promise<boolean> {
  let answer;
  try {
    answer = await daemonRpc.signForumNotificationsSeen();
  } catch (error) {
    log.error(`Forum seen: the daemon got no answer: ${String(error)}`);
    return false;
  }
  if (!isSuccess(answer.status)) {
    log.error(`Forum seen: provider returned HTTP ${answer.status}`);
    return false;
  }
  return true;
}

function isSuccess(status: number): boolean {
  return status >= 200 && status < 300;
}
