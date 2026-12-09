import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import Account, { BETA_GRANT_PENDING_TIMEOUT_MS } from '../../src/main/account';
import type { DaemonRpc } from '../../src/main/daemon-rpc';
import {
  AccountDataResponse,
  AuthFailedError,
  DeviceEvent,
  ErrorStateCause,
  TunnelState,
  VoucherResponse,
} from '../../src/shared/daemon-rpc-types';

const pubkey = '0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef';
const activatedExpiry = '2099-10-01T00:00:00.000Z';
const disconnected: TunnelState = { state: 'disconnected', lockedDown: false };

function makeDaemon(overrides: Partial<Record<string, unknown>> = {}) {
  const noSubscription: AccountDataResponse = { type: 'error', error: 'no-subscription' };
  const activated: VoucherResponse = {
    type: 'success',
    newExpiry: activatedExpiry,
    secondsAdded: 3600,
  };
  return {
    isConnected: true,
    createNewAccount: vi.fn().mockResolvedValue(pubkey),
    submitVoucher: vi.fn().mockResolvedValue(activated),
    getAccountData: vi.fn().mockResolvedValue(noSubscription),
    getAccountHistory: vi.fn().mockResolvedValue(undefined),
    ...overrides,
  };
}

function makeDelegate(tunnelState: TunnelState = disconnected) {
  return {
    onDeviceEvent: vi.fn(),
    onAccountData: vi.fn(),
    getTunnelState: vi.fn().mockReturnValue(tunnelState),
    getLocale: vi.fn().mockReturnValue('en'),
    notify: vi.fn(),
    closeNotificationsInCategory: vi.fn(),
  };
}

const loggedIn: DeviceEvent = {
  deviceState: { type: 'logged in', warrenIdentity: { pubkey } },
} as unknown as DeviceEvent;

// The beta access used to be requested only at step 3 of the onboarding
// wizard. A first run whose window hid before that step left the wallet
// registered nowhere and every screen saying "out of time" (topic 195).
// Registering at creation is idempotent server side, so the wizard step
// becomes a confirmation rather than the only chance.
describe('Account.createNewAccount on a beta build', () => {
  beforeEach(() => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  it('asks the daemon for the beta auto-voucher right after the wallet is minted', async () => {
    const daemon = makeDaemon();
    const account = new Account(makeDelegate(), daemon as unknown as DaemonRpc, {
      betaBuild: true,
    });
    account.handleDeviceEvent(loggedIn);

    await expect(account.createNewAccount()).resolves.toBe(pubkey);
    await vi.waitFor(() => expect(daemon.submitVoucher).toHaveBeenCalledWith(''));
    await vi.waitFor(() => expect(account.accountData?.expiry).toBe(activatedExpiry));
  });

  it('leaves a prod build alone: no voucher call, the checkout owns activation', async () => {
    const daemon = makeDaemon();
    const account = new Account(makeDelegate(), daemon as unknown as DaemonRpc, {
      betaBuild: false,
    });
    account.handleDeviceEvent(loggedIn);

    await account.createNewAccount();
    await vi.advanceTimersByTimeAsync(50);
    expect(daemon.submitVoucher).not.toHaveBeenCalled();
  });

  it('still returns the wallet when the activation fails, the wizard retries it', async () => {
    const daemon = makeDaemon({
      submitVoucher: vi.fn().mockRejectedValue(new Error('offline')),
    });
    const account = new Account(makeDelegate(), daemon as unknown as DaemonRpc, {
      betaBuild: true,
    });
    account.handleDeviceEvent(loggedIn);

    await expect(account.createNewAccount()).resolves.toBe(pubkey);
    await vi.advanceTimersByTimeAsync(50);
    expect(daemon.submitVoucher).toHaveBeenCalledTimes(1);
  });
});

// The first subscription read of a new beta wallet can answer 404 before its
// grant does. While the grant is on its way that read is the state it is about
// to replace, so the app holds the out-of-time verdict back, as Android and
// iOS do, for at most the same 45 s.
describe('the beta grant pending state of a new wallet', () => {
  beforeEach(() => {
    vi.useFakeTimers();
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  function deferredVoucher() {
    let answer: (response: VoucherResponse) => void = () => {};
    const submitVoucher = vi.fn(
      () =>
        new Promise<VoucherResponse>((resolve) => {
          answer = resolve;
        }),
    );
    return { submitVoucher, answer: (response: VoucherResponse) => answer(response) };
  }

  function betaAccount(daemon: ReturnType<typeof makeDaemon>, betaBuild = true) {
    const account = new Account(makeDelegate(), daemon as unknown as DaemonRpc, { betaBuild });
    account.handleDeviceEvent(loggedIn);
    return account;
  }

  it('is up from the moment the creation returns until the grant has published its expiry', async () => {
    const voucher = deferredVoucher();
    const account = betaAccount(makeDaemon({ submitVoucher: voucher.submitVoucher }));

    await account.createNewAccount();
    expect(account.betaGrantPending).toBe(true);
    await vi.advanceTimersByTimeAsync(10_000);
    expect(account.betaGrantPending).toBe(true);

    voucher.answer({ type: 'success', newExpiry: activatedExpiry, secondsAdded: 3600 });
    await vi.advanceTimersByTimeAsync(0);

    expect(account.betaGrantPending).toBe(false);
    expect(account.accountData?.expiry).toBe(activatedExpiry);
  });

  it('ends when the grant is refused', async () => {
    const voucher = deferredVoucher();
    const account = betaAccount(makeDaemon({ submitVoucher: voucher.submitVoucher }));

    await account.createNewAccount();
    voucher.answer({ type: 'error' });
    await vi.advanceTimersByTimeAsync(0);

    expect(account.betaGrantPending).toBe(false);
  });

  it('ends at 45 s when the grant never answers', async () => {
    const account = betaAccount(
      makeDaemon({ submitVoucher: vi.fn(() => new Promise<VoucherResponse>(() => {})) }),
    );

    await account.createNewAccount();
    await vi.advanceTimersByTimeAsync(BETA_GRANT_PENDING_TIMEOUT_MS - 1);
    expect(account.betaGrantPending).toBe(true);

    await vi.advanceTimersByTimeAsync(2);
    expect(account.betaGrantPending).toBe(false);
  });

  it('is never up for a prod creation or a restored wallet', async () => {
    const pending = vi.fn(() => new Promise<VoucherResponse>(() => {}));
    const prod = betaAccount(makeDaemon({ submitVoucher: pending }), false);
    const restored = betaAccount(
      makeDaemon({
        submitVoucher: pending,
        setWarrenMnemonic: vi.fn().mockResolvedValue(undefined),
      }),
    );

    await prod.createNewAccount();
    await (
      restored as unknown as { setWarrenMnemonic(m: string): Promise<unknown> }
    ).setWarrenMnemonic('restored phrase');

    expect(prod.betaGrantPending).toBe(false);
    expect(restored.betaGrantPending).toBe(false);
  });

  it('ends as soon as an exit refuses the account, which no grant on its way overrides', async () => {
    const account = betaAccount(
      makeDaemon({ submitVoucher: vi.fn(() => new Promise<VoucherResponse>(() => {})) }),
    );
    await account.createNewAccount();

    account.handleTunnelState({
      state: 'error',
      details: {
        cause: ErrorStateCause.isOffline,
      },
    } as TunnelState);
    expect(account.betaGrantPending).toBe(true);

    account.handleTunnelState({
      state: 'error',
      details: {
        cause: ErrorStateCause.authFailed,
        authFailedError: AuthFailedError.expiredAccount,
      },
    } as TunnelState);
    expect(account.betaGrantPending).toBe(false);
  });

  it('ends when the wallet is left, so the next one is read as it is', async () => {
    const account = betaAccount(
      makeDaemon({ submitVoucher: vi.fn(() => new Promise<VoucherResponse>(() => {})) }),
    );
    await account.createNewAccount();

    account.handleDeviceEvent({ deviceState: { type: 'logged out' } } as unknown as DeviceEvent);

    expect(account.betaGrantPending).toBe(false);
  });

  it('keeps a second creation pending when the window of the first one closes', async () => {
    const first = deferredVoucher();
    const second = deferredVoucher();
    const submitVoucher = vi
      .fn()
      .mockImplementationOnce(first.submitVoucher)
      .mockImplementationOnce(second.submitVoucher);
    const account = betaAccount(makeDaemon({ submitVoucher }));

    await account.createNewAccount();
    await account.createNewAccount();
    first.answer({ type: 'error' });
    await vi.advanceTimersByTimeAsync(0);

    expect(account.betaGrantPending).toBe(true);
  });
});

// An expired expiry with a tunnel that is not "disconnected" (blocked, or
// connecting) took the scheduling branch meant for a live subscription:
// `expiry - now - 3 days` is negative, `setTimeout` clamps it to 1 ms, and
// the main process re-ran the same evaluation about a thousand times a
// second until the state changed. Suppressing the toast on a
// never-activated beta wallet would have widened that spin to every fresh
// install, so the expired case now settles instead of scheduling.
describe('Account expiry scheduling on an expired account', () => {
  beforeEach(() => {
    vi.useFakeTimers();
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  it('does not spin when the expiry is past and the toast is not shown', async () => {
    const blocked: TunnelState = {
      state: 'error',
      details: { cause: 'is_offline' },
    } as unknown as TunnelState;
    const delegate = makeDelegate(blocked);
    const daemon = makeDaemon();
    const account = new Account(delegate, daemon as unknown as DaemonRpc, { betaBuild: true });
    account.handleDeviceEvent(loggedIn);

    await vi.advanceTimersByTimeAsync(5_000);

    expect(delegate.notify).not.toHaveBeenCalled();
    expect(delegate.closeNotificationsInCategory.mock.calls.length).toBeLessThan(10);
  });
});
