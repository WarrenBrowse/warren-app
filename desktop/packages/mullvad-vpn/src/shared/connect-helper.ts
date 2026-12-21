import { TunnelState } from './daemon-rpc-types';

// An account out of time is refused by every exit, and the kill switch then
// walls the host: offering it Connect or Reconnect turns the click into a cut.
export function connectEnabled(
  connectedToDaemon: boolean,
  loggedIn: boolean,
  tunnelState: TunnelState['state'],
  outOfTime: boolean,
) {
  return (
    connectedToDaemon &&
    loggedIn &&
    !outOfTime &&
    (tunnelState === 'disconnected' || tunnelState === 'disconnecting' || tunnelState === 'error')
  );
}

export function reconnectEnabled(
  connectedToDaemon: boolean,
  loggedIn: boolean,
  tunnelState: TunnelState['state'],
  outOfTime: boolean,
) {
  return (
    connectedToDaemon &&
    loggedIn &&
    !outOfTime &&
    (tunnelState === 'connected' || tunnelState === 'connecting' || tunnelState === 'error')
  );
}

// Disconnecting while logged out is allowed since it's possible to "connect" and end up in the
// blocked state with the CLI.
export function disconnectEnabled(connectedToDaemon: boolean, tunnelState: TunnelState['state']) {
  return (
    connectedToDaemon &&
    (tunnelState === 'connected' || tunnelState === 'connecting' || tunnelState === 'error')
  );
}
