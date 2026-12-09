import { hasExpired, heldByBetaGrant } from '../../../shared/account-expiry';
import { WarrenPubKey } from '../../../shared/daemon-rpc-types';
import { ForumIdentity } from '../../../shared/forum-identity';
import { RenewalUiState } from '../../../shared/renewal';
import { ReduxAction } from '../store';

type LoginMethod = 'existing_account' | 'new_account';
type ExpiredState = 'expired' | 'time_added';

export type LoginState =
  | { type: 'none'; deviceRevoked: boolean }
  | { type: 'logging in'; method: LoginMethod }
  // A new account has been minted + logged in daemon-side, but the GUI
  // is holding on the login screen until the user backs up the freshly
  // generated recovery phrase. Carries the new pubkey so the backup
  // step can finalize via `accountCreated`.
  | { type: 'backup-pending'; pubkey: WarrenPubKey }
  | { type: 'ok'; method: LoginMethod; expiredState?: ExpiredState }
  | { type: 'failed'; method: 'new_account'; error: Error };
export interface IAccountReduxState {
  pubkey?: WarrenPubKey;
  pubkeyHistory?: WarrenPubKey;
  expiry?: string; // ISO8601
  status: LoginState;
  // Mirror of the main-process purchase poll (app-initiated checkout).
  // Drives the "Checking..." labels in the paywall views.
  purchaseInFlight: boolean;
  // Mirror of the main process: the beta grant of a wallet just created here
  // has not answered yet, so a never-activated read is no out-of-time verdict.
  betaGrantPending: boolean;
  // Device-held auto-renewal mandate display state; undefined
  // when the logged-in account holds none.
  renewalState?: RenewalUiState;
  // This wallet's community-forum identity: the public handle and the slot
  // this installation occupies in the broadcast activity digest. Undefined
  // until the user has signed in to the forum at least once, since both are
  // minted server side and the app can compute neither.
  forumIdentity?: ForumIdentity;
  // Unread forum notifications. Computed in the main process from the
  // broadcast digest and from whatever the app last observed for itself, so
  // the bell, the tray dot and the desktop banner all read one number.
  forumUnread: number;
}

const initialState: IAccountReduxState = {
  pubkey: undefined,
  pubkeyHistory: undefined,
  expiry: undefined,
  status: { type: 'none', deviceRevoked: false },
  purchaseInFlight: false,
  betaGrantPending: false,
  renewalState: undefined,
  forumIdentity: undefined,
  forumUnread: 0,
};

function outOfTime(expiry: string, betaGrantPending: boolean): boolean {
  return hasExpired(expiry) && !heldByBetaGrant(expiry, betaGrantPending);
}

export default function (
  state: IAccountReduxState = initialState,
  action: ReduxAction,
): IAccountReduxState {
  switch (action.type) {
    case 'LOGGED_IN':
      return {
        ...state,
        status: {
          type: 'ok',
          method: 'existing_account',
        },
        pubkey: action.pubkey,
      };
    case 'LOGGED_OUT':
      return {
        ...state,
        status: { type: 'none', deviceRevoked: false },
        pubkey: undefined,
        expiry: undefined,
        forumIdentity: undefined,
      };
    case 'DEVICE_REVOKED':
      return {
        ...state,
        status: { type: 'none', deviceRevoked: true },
      };
    case 'START_CREATE_ACCOUNT':
      return {
        ...state,
        status: { type: 'logging in', method: 'new_account' },
      };
    case 'CREATE_ACCOUNT_FAILED':
      return {
        ...state,
        status: { type: 'failed', method: 'new_account', error: action.error },
      };
    case 'ACCOUNT_AWAITING_BACKUP':
      return {
        ...state,
        status: { type: 'backup-pending', pubkey: action.pubkey },
        pubkey: action.pubkey,
      };
    case 'ACCOUNT_CREATED':
      // A wallet whose beta access was already granted at creation lands
      // straight on the wizard; only a wallet with no time yet goes through
      // the out-of-time screen, and not while its grant is still on its way.
      return {
        ...state,
        status: {
          type: 'ok',
          method: 'new_account',
          expiredState: outOfTime(action.expiry, state.betaGrantPending) ? 'expired' : undefined,
        },
        pubkey: action.pubkey,
        expiry: action.expiry,
      };
    case 'ACCOUNT_SETUP_FINISHED':
      return {
        ...state,
        status: { type: 'ok', method: 'existing_account' },
      };
    case 'UPDATE_PUBKEY_HISTORY':
      return {
        ...state,
        pubkeyHistory: action.pubkeyHistory,
      };
    case 'UPDATE_ACCOUNT_EXPIRY': {
      const status = { ...state.status };
      const expired =
        action.expired === true && heldByBetaGrant(action.expiry, state.betaGrantPending)
          ? false
          : action.expired;
      if (status.type === 'ok') {
        if (expired) {
          status.expiredState = 'expired';
        } else if (
          status.expiredState === 'expired' &&
          expired === false &&
          // If the system clock changes from something that makes the expiry out of time, backwards
          // to something that is before the expiry, then the time added view shouldn't be displayed
          // since the expiry hasn't changed.
          state.expiry !== action.expiry
        ) {
          status.expiredState = 'time_added';
        } else {
          status.expiredState = undefined;
        }
      }

      return {
        ...state,
        expiry: action.expiry,
        status,
      };
    }
    case 'UPDATE_BETA_GRANT_PENDING': {
      // The verdict the pending grant held back is due the moment it ends.
      const status = { ...state.status };
      if (
        status.type === 'ok' &&
        state.expiry !== undefined &&
        status.expiredState !== 'time_added'
      ) {
        status.expiredState = outOfTime(state.expiry, action.betaGrantPending)
          ? 'expired'
          : undefined;
      }
      return {
        ...state,
        betaGrantPending: action.betaGrantPending,
        status,
      };
    }
    case 'UPDATE_PURCHASE_IN_FLIGHT':
      return {
        ...state,
        purchaseInFlight: action.purchaseInFlight,
      };
    case 'UPDATE_RENEWAL_STATE':
      return {
        ...state,
        renewalState: action.renewalState,
      };
    case 'UPDATE_FORUM_IDENTITY':
      return {
        ...state,
        forumIdentity: action.forumIdentity,
      };
    case 'UPDATE_FORUM_UNREAD':
      return {
        ...state,
        forumUnread: action.forumUnread,
      };
  }

  return state;
}
